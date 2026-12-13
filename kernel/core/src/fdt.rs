//! Architecture-independent Flattened DeviceTree (FDT v17) parser and board discovery for
//! `badger-core`.
//!
//! Validates big-endian Devicetree blobs (Devicetree Specification v0.4) in `#![no_std]` with
//! `#![forbid(unsafe_code)]` and zero heap allocation, discovering:
//! - Board model / root compatible label ([`BoardLabel`])
//! - Physical RAM spans ([`PhysicalSpan`]) and `/memreserve/` exclusions
//! - CPU count (`/cpus` nodes with `device_type = "cpu"`)
//! - Core boot peripherals ([`DeviceKind::Pl011Uart`], [`DeviceKind::GicV2`],
//!   [`DeviceKind::ArmGenericTimer`], and [`DeviceKind::VirtioMmio`]) with GIC SPI/PPI decoding
//!
//! Composes cleanly via the [`DeviceTree`] contract, decorators ([`BoundedDeviceTree`],
//! [`ReservedBlobDeviceTree`]), the [`SafeDeviceTree`] envelope, and fail-fast [`FakeDeviceTree`].

use core::fmt;

use crate::console::{Console, Scribe};
use crate::domain::{FrameAddress, IrqLine};
use crate::frame::FrameSpan;

const FDT_MAGIC: u32 = 0xd00d_feed;
const FDT_HEADER_BYTES: usize = 40;
const FDT_MIN_VERSION: u32 = 17;
const FDT_BEGIN_NODE: u32 = 0x0000_0001;
const FDT_END_NODE: u32 = 0x0000_0002;
const FDT_PROP: u32 = 0x0000_0003;
const FDT_NOP: u32 = 0x0000_0004;
const FDT_END: u32 = 0x0000_0009;

const MAX_FDT_DEPTH: usize = 16;
const MAX_LABEL_BYTES: usize = 64;
const DEFAULT_ADDRESS_CELLS: u32 = 2;
const DEFAULT_SIZE_CELLS: u32 = 1;
const PAGE_BYTES: u64 = 4096;

const GIC_IRQ_SPI: u32 = 0;
const GIC_IRQ_PPI: u32 = 1;
const GIC_SPI_BASE: u32 = 32;
const GIC_PPI_BASE: u32 = 16;

const DEFAULT_MAX_RAM: usize = 4;
const DEFAULT_MAX_RESERVED: usize = 8;
const DEFAULT_MAX_PERIPHERALS: usize = 8;

/// Typed failure produced when validating or parsing a Flattened DeviceTree blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FdtFault {
    /// Input byte slice is shorter than the FDT header or declared `totalsize`.
    Truncated,
    /// Leading 4 bytes do not match big-endian `0xd00d_feed`.
    InvalidMagic,
    /// FDT version is below v17 or incompatible (`last_comp_version > 17`).
    UnsupportedVersion,
    /// Header offsets or sizes overflow or exceed `totalsize`.
    InvalidHeader,
    /// Structure block (`4`-byte) or memory reservation block (`8`-byte) is misaligned.
    UnalignedBlock,
    /// Structure block contains an unknown token or terminates before `FDT_END`.
    UnexpectedToken,
    /// A node name or property string lacks a terminating NUL byte within its block.
    UnterminatedString,
    /// Node nesting exceeds `MAX_FDT_DEPTH`.
    DepthExceeded,
    /// `FDT_END_NODE` or `FDT_END` occurred with mismatched open node depth.
    UnbalancedNode,
    /// A property value (`#address-cells`, `#size-cells`, `reg`, `interrupts`) is malformed.
    MalformedProperty,
    /// No usable physical RAM region was discovered or RAM is below the configured minimum.
    InsufficientMemory,
    /// Zero CPUs were discovered in the device tree.
    NoCpusDiscovered,
    /// Fixed-capacity table in [`BoardInventory`] could not accommodate another entry.
    CapacityExceeded,
}

impl fmt::Display for FdtFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("fdt blob truncated"),
            Self::InvalidMagic => f.write_str("invalid fdt magic (expected 0xd00dfeed)"),
            Self::UnsupportedVersion => f.write_str("unsupported fdt version (expected >= 17)"),
            Self::InvalidHeader => f.write_str("invalid fdt header block bounds"),
            Self::UnalignedBlock => f.write_str("unaligned fdt structure or reservation block"),
            Self::UnexpectedToken => f.write_str("unexpected token in fdt structure block"),
            Self::UnterminatedString => f.write_str("unterminated string in fdt blob"),
            Self::DepthExceeded => f.write_str("fdt node nesting depth exceeded"),
            Self::UnbalancedNode => f.write_str("unbalanced fdt node open/close"),
            Self::MalformedProperty => f.write_str("malformed fdt property encoding"),
            Self::InsufficientMemory => f.write_str("insufficient physical RAM in fdt"),
            Self::NoCpusDiscovered => f.write_str("no CPUs discovered in fdt"),
            Self::CapacityExceeded => f.write_str("board inventory capacity exceeded"),
        }
    }
}

/// Validated non-empty, non-overflowing physical byte span `[base .. base + size)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalSpan {
    base: u64,
    size: u64,
}

impl PhysicalSpan {
    const fn from_parts(base: u64, size: u64) -> Self {
        Self { base, size }
    }

    /// Constructs a [`PhysicalSpan`] if `size > 0` and `base + size` does not overflow `u64`.
    #[must_use]
    pub const fn new(base: u64, size: u64) -> Option<Self> {
        if size == 0 {
            return None;
        }
        if base.checked_add(size).is_none() {
            return None;
        }
        Some(Self::from_parts(base, size))
    }

    /// Inclusive physical base byte address.
    #[must_use]
    pub const fn base(self) -> u64 {
        self.base
    }

    /// Non-zero byte length of the span.
    #[must_use]
    pub const fn size(self) -> u64 {
        self.size
    }

    /// Exclusive physical end byte address (`base + size`).
    #[must_use]
    pub const fn end(self) -> u64 {
        self.base + self.size
    }

    /// Returns `true` if `other` lies completely inside `[self.base .. self.end)`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        other.base >= self.base && other.end() <= self.end()
    }

    /// Returns `true` if `self` and `other` share at least one physical byte.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.base < other.end() && other.base < self.end()
    }

    /// Returns the smallest [`PhysicalSpan`] covering both `self` and `other`.
    #[must_use]
    pub const fn covering(self, other: Self) -> Self {
        let base = if self.base < other.base {
            self.base
        } else {
            other.base
        };
        let end = if self.end() > other.end() {
            self.end()
        } else {
            other.end()
        };
        Self::from_parts(base, end - base)
    }

    /// Converts a 4 KiB-aligned span into a [`FrameSpan`] of whole 4 KiB frames.
    #[must_use]
    pub fn to_frame_span(self) -> Option<FrameSpan> {
        if !self.size.is_multiple_of(PAGE_BYTES) {
            return None;
        }
        let base = FrameAddress::from_aligned(self.base)?;
        let frames = usize::try_from(self.size / PAGE_BYTES).ok()?;
        Some(FrameSpan::new(base, frames))
    }
}

impl fmt::Display for PhysicalSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#010x}..{:#010x}", self.base, self.end())
    }
}

/// Fixed-capacity stack-allocated UTF-8 label for board model / compatible strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardLabel {
    bytes: [u8; MAX_LABEL_BYTES],
    len: u8,
}

impl BoardLabel {
    const fn from_parts(bytes: [u8; MAX_LABEL_BYTES], len: u8) -> Self {
        Self { bytes, len }
    }

    /// Constructs an empty [`BoardLabel`].
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([0; MAX_LABEL_BYTES], 0)
    }

    /// Copies up to 64 ASCII/UTF-8 bytes from `text` into a [`BoardLabel`].
    #[must_use]
    pub fn from_str_truncating(text: &str) -> Self {
        let mut bytes = [0_u8; MAX_LABEL_BYTES];
        let mut len = 0_usize;
        for ch in text.chars() {
            let mut buf = [0_u8; 4];
            let encoded = ch.encode_utf8(&mut buf).as_bytes();
            if len + encoded.len() > MAX_LABEL_BYTES {
                break;
            }
            bytes[len..len + encoded.len()].copy_from_slice(encoded);
            len += encoded.len();
        }
        Self::from_parts(bytes, len as u8)
    }

    /// Returns the stored label as a `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }

    /// Returns `true` when no label bytes have been stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Display for BoardLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hardware peripheral class recognized during DeviceTree discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// ARM PrimeCell PL011 UART (`arm,pl011`).
    Pl011Uart,
    /// ARM Generic Interrupt Controller v2 (`arm,cortex-a15-gic`, `arm,gic-400`).
    GicV2,
    /// ARMv7/ARMv8 Generic Timer (`arm,armv8-timer`, `arm,armv7-timer`).
    ArmGenericTimer,
    /// VirtIO MMIO transport device (`virtio,mmio`).
    VirtioMmio,
    /// Broadcom / Raspberry Pi GPIO controller (`brcm,bcm2835-gpio`, `brcm,bcm2711-gpio`,
    /// `raspberrypi,rp1-gpio`).
    BcmGpio,
    /// Broadcom VideoCore Property Mailbox (`brcm,bcm2835-mbox`).
    BcmMailbox,
    /// Broadcom Central SoC DMA controller (`brcm,bcm2835-dma`, `brcm,bcm2711-dma`).
    BcmDma,
    /// Broadcom / Arasan SDHCI / EMMC2 controller (`brcm,bcm2835-sdhci`, `brcm,bcm2711-emmc2`,
    /// `brcm,bcm2835-sdhost`, `arasan,sdhci-8.9a`).
    BcmEmmc,
    /// 16550A-compatible UART (`ns16550a`, `ns16550`, `snps,dw-apb-uart`).
    Ns16550Uart,
    /// RISC-V Platform-Level Interrupt Controller (`riscv,plic0`, `sifive,plic-1.0.0`).
    RiscvPlic,
    /// RISC-V Core-Local Interruptor (`riscv,clint0`, `sifive,clint0`).
    RiscvClint,
}

/// Discovered hardware peripheral descriptor (primary/secondary MMIO apertures + optional IRQ).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeripheralEntry {
    kind: DeviceKind,
    mmio: Option<PhysicalSpan>,
    secondary_mmio: Option<PhysicalSpan>,
    irq: Option<IrqLine>,
}

impl PeripheralEntry {
    /// Code-free primary constructor binding peripheral `kind`, MMIO spans, and `irq`.
    #[must_use]
    pub const fn new(
        kind: DeviceKind,
        mmio: Option<PhysicalSpan>,
        secondary_mmio: Option<PhysicalSpan>,
        irq: Option<IrqLine>,
    ) -> Self {
        Self {
            kind,
            mmio,
            secondary_mmio,
            irq,
        }
    }

    /// Peripheral class.
    #[must_use]
    pub const fn kind(self) -> DeviceKind {
        self.kind
    }

    /// Primary MMIO register aperture (e.g., UART base or `GICD` distributor).
    #[must_use]
    pub const fn mmio(self) -> Option<PhysicalSpan> {
        self.mmio
    }

    /// Secondary MMIO register aperture (e.g., `GICC` CPU interface for `GicV2`).
    #[must_use]
    pub const fn secondary_mmio(self) -> Option<PhysicalSpan> {
        self.secondary_mmio
    }

    /// Decoded GIC interrupt line (`SPI` = `32 + n`, `PPI` = `16 + n`).
    #[must_use]
    pub const fn irq(self) -> Option<IrqLine> {
        self.irq
    }
}

/// Fixed-capacity list of [`PhysicalSpan`] entries without heap allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpanList<const N: usize> {
    entries: [Option<PhysicalSpan>; N],
    count: usize,
}

impl<const N: usize> SpanList<N> {
    const fn from_parts(entries: [Option<PhysicalSpan>; N], count: usize) -> Self {
        Self { entries, count }
    }

    /// Constructs an empty [`SpanList`].
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([None; N], 0)
    }

    /// Appends `span`, returning [`FdtFault::CapacityExceeded`] when full.
    pub fn push(&mut self, span: PhysicalSpan) -> Result<(), FdtFault> {
        if self.count >= N {
            return Err(FdtFault::CapacityExceeded);
        }
        self.entries[self.count] = Some(span);
        self.count += 1;
        Ok(())
    }

    /// Number of stored spans.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` if no spans have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns the span at `index`, if present.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<PhysicalSpan> {
        if index < self.count {
            self.entries[index]
        } else {
            None
        }
    }

    /// Sums the byte sizes of all recorded spans using saturating addition.
    #[must_use]
    pub fn total_bytes(&self) -> u64 {
        let mut total = 0_u64;
        let mut i = 0;
        while i < self.count {
            if let Some(span) = self.entries[i] {
                total = total.saturating_add(span.size());
            }
            i += 1;
        }
        total
    }

    /// Returns `true` if any stored span contains `candidate`.
    #[must_use]
    pub fn contains_span(&self, candidate: PhysicalSpan) -> bool {
        let mut i = 0;
        while i < self.count {
            if let Some(span) = self.entries[i] {
                if span.contains(candidate) {
                    return true;
                }
            }
            i += 1;
        }
        false
    }

    /// Returns `true` if any stored span overlaps `candidate`.
    #[must_use]
    pub fn overlaps_any(&self, candidate: PhysicalSpan) -> bool {
        let mut i = 0;
        while i < self.count {
            if let Some(span) = self.entries[i] {
                if span.overlaps(candidate) {
                    return true;
                }
            }
            i += 1;
        }
        false
    }
}

impl<const N: usize> Default for SpanList<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Fixed-capacity list of [`PeripheralEntry`] records plus total `virtio,mmio` tally, span, and
/// base IRQ line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeripheralList<const N: usize> {
    entries: [Option<PeripheralEntry>; N],
    count: usize,
    virtio_total: u16,
    virtio_span: Option<PhysicalSpan>,
    virtio_irq_base: Option<IrqLine>,
}

impl<const N: usize> PeripheralList<N> {
    const fn from_parts(
        entries: [Option<PeripheralEntry>; N],
        count: usize,
        virtio_total: u16,
        virtio_span: Option<PhysicalSpan>,
        virtio_irq_base: Option<IrqLine>,
    ) -> Self {
        Self {
            entries,
            count,
            virtio_total,
            virtio_span,
            virtio_irq_base,
        }
    }

    /// Constructs an empty [`PeripheralList`].
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([None; N], 0, 0, None, None)
    }

    /// Records `entry`. Always increments `virtio_total` and extends `virtio_span` for
    /// [`DeviceKind::VirtioMmio`] even if the fixed-capacity catalog has already filled with
    /// earlier slots. Core non-VirtIO peripherals displace the last `VirtioMmio` entry when full
    /// so bus slots never starve boot devices (UART, GIC, Timer).
    pub fn record(&mut self, entry: PeripheralEntry) -> Result<(), FdtFault> {
        if entry.kind() == DeviceKind::VirtioMmio {
            self.virtio_total = self.virtio_total.saturating_add(1);
            if let Some(span) = entry.mmio() {
                self.virtio_span = Some(match self.virtio_span {
                    Some(existing) => existing.covering(span),
                    None => span,
                });
            }
            if let Some(irq) = entry.irq() {
                self.virtio_irq_base = Some(match self.virtio_irq_base {
                    Some(existing) if existing.raw() <= irq.raw() => existing,
                    _ => irq,
                });
            }
            if self.count < N {
                self.entries[self.count] = Some(entry);
                self.count += 1;
            }
            return Ok(());
        }
        if self.count < N {
            self.entries[self.count] = Some(entry);
            self.count += 1;
            return Ok(());
        }
        let mut idx = self.count;
        while idx > 0 {
            idx -= 1;
            if let Some(existing) = self.entries[idx] {
                if existing.kind() == DeviceKind::VirtioMmio {
                    self.entries[idx] = Some(entry);
                    return Ok(());
                }
            }
        }
        Err(FdtFault::CapacityExceeded)
    }

    /// Number of cataloged peripherals.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` if no peripherals have been cataloged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns the cataloged peripheral at `index`, if present.
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<PeripheralEntry> {
        if index < self.count {
            self.entries[index]
        } else {
            None
        }
    }

    /// Returns the first cataloged peripheral matching `kind`.
    #[must_use]
    pub fn first(&self, kind: DeviceKind) -> Option<PeripheralEntry> {
        let mut i = 0;
        while i < self.count {
            if let Some(entry) = self.entries[i] {
                if entry.kind() == kind {
                    return Some(entry);
                }
            }
            i += 1;
        }
        None
    }

    /// Total number of `virtio,mmio` devices discovered in the tree.
    #[must_use]
    pub const fn virtio_total(&self) -> u16 {
        self.virtio_total
    }

    /// Bounding physical MMIO span covering every discovered `virtio,mmio` slot, if any.
    #[must_use]
    pub const fn virtio_span(&self) -> Option<PhysicalSpan> {
        self.virtio_span
    }

    /// Lowest GIC/PLIC interrupt line discovered across `virtio,mmio` slots, if any.
    #[must_use]
    pub const fn virtio_irq_base(&self) -> Option<IrqLine> {
        self.virtio_irq_base
    }
}

impl<const N: usize> Default for PeripheralList<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// ARM PSCI v0.2+ firmware conduit advertised by a `/psci` Devicetree node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PsciConduit {
    /// Hypervisor call conduit (`method = "hvc"`).
    Hvc,
    /// Secure monitor call conduit (`method = "smc"`).
    Smc,
}

impl PsciConduit {
    /// Human-readable conduit label matching the Devicetree `method` property.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hvc => "hvc",
            Self::Smc => "smc",
        }
    }
}

/// Immutable board topology discovered from a Flattened DeviceTree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardInventory<
    const MAX_RAM: usize = DEFAULT_MAX_RAM,
    const MAX_RESV: usize = DEFAULT_MAX_RESERVED,
    const MAX_DEVS: usize = DEFAULT_MAX_PERIPHERALS,
> {
    model: BoardLabel,
    cpu_count: u16,
    ram: SpanList<MAX_RAM>,
    reserved: SpanList<MAX_RESV>,
    peripherals: PeripheralList<MAX_DEVS>,
    psci_conduit: Option<PsciConduit>,
}

impl<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize>
    BoardInventory<MAX_RAM, MAX_RESV, MAX_DEVS>
{
    /// Code-free primary constructor binding discovered board properties including PSCI conduit.
    #[must_use]
    pub const fn with_psci(
        model: BoardLabel,
        cpu_count: u16,
        ram: SpanList<MAX_RAM>,
        reserved: SpanList<MAX_RESV>,
        peripherals: PeripheralList<MAX_DEVS>,
        psci_conduit: Option<PsciConduit>,
    ) -> Self {
        Self {
            model,
            cpu_count,
            ram,
            reserved,
            peripherals,
            psci_conduit,
        }
    }

    /// Secondary constructor binding board properties without an advertised PSCI conduit.
    #[must_use]
    pub const fn new(
        model: BoardLabel,
        cpu_count: u16,
        ram: SpanList<MAX_RAM>,
        reserved: SpanList<MAX_RESV>,
        peripherals: PeripheralList<MAX_DEVS>,
    ) -> Self {
        Self::with_psci(model, cpu_count, ram, reserved, peripherals, None)
    }

    /// Discovered ARM PSCI v0.2+ conduit (`hvc` or `smc`), if advertised by the Devicetree.
    #[must_use]
    pub const fn psci_conduit(&self) -> Option<PsciConduit> {
        self.psci_conduit
    }

    /// Board model or root compatible label.
    #[must_use]
    pub fn model(&self) -> &str {
        if self.model.is_empty() {
            "unknown"
        } else {
            self.model.as_str()
        }
    }

    /// Number of discovered CPU nodes.
    #[must_use]
    pub const fn cpu_count(&self) -> u16 {
        self.cpu_count
    }

    /// Discovered physical RAM spans.
    #[must_use]
    pub const fn ram(&self) -> &SpanList<MAX_RAM> {
        &self.ram
    }

    /// Primary (first) physical RAM span, if any.
    #[must_use]
    pub const fn primary_ram(&self) -> Option<PhysicalSpan> {
        self.ram.get(0)
    }

    /// Total physical RAM size in bytes across all discovered `/memory` nodes.
    #[must_use]
    pub fn total_ram_bytes(&self) -> u64 {
        self.ram.total_bytes()
    }

    /// Reserved physical memory spans (`/memreserve/` plus any decorator-added reservations).
    #[must_use]
    pub const fn reserved(&self) -> &SpanList<MAX_RESV> {
        &self.reserved
    }

    /// Discovered peripheral catalog.
    #[must_use]
    pub const fn peripherals(&self) -> &PeripheralList<MAX_DEVS> {
        &self.peripherals
    }

    /// Convenience lookup for the first peripheral matching `kind`.
    #[must_use]
    pub fn first_device(&self, kind: DeviceKind) -> Option<PeripheralEntry> {
        self.peripherals.first(kind)
    }

    /// Bounding physical MMIO span covering all discovered `virtio,mmio` slots, if any.
    #[must_use]
    pub const fn virtio_span(&self) -> Option<PhysicalSpan> {
        self.peripherals.virtio_span()
    }

    /// Returns `true` if `candidate` lies inside a discovered RAM span and does not overlap any
    /// reserved memory span.
    #[must_use]
    pub fn is_ram_usable(&self, candidate: PhysicalSpan) -> bool {
        self.ram.contains_span(candidate) && !self.reserved.overlaps_any(candidate)
    }

    /// Returns a copy of this inventory with an additional reserved `span`.
    pub fn with_reserved(mut self, span: PhysicalSpan) -> Result<Self, FdtFault> {
        self.reserved.push(span)?;
        Ok(self)
    }

    /// Reports the discovered hardware topology onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        let total_mib = self.total_ram_bytes() / (1024 * 1024);
        let ram_desc = self.primary_ram();
        let mut scribe = Scribe::new(console);
        match ram_desc {
            Some(ram) => scribe.inscribe_line(format_args!(
                "Board '{}' (CPUs={}, RAM={} ({} MiB), reserved={}, devs={}, virtio={})",
                self.model(),
                self.cpu_count,
                ram,
                total_mib,
                self.reserved.len(),
                self.peripherals.len(),
                self.peripherals.virtio_total(),
            )),
            None => scribe.inscribe_line(format_args!(
                "Board '{}' (CPUs={}, RAM=none, reserved={}, devs={}, virtio={})",
                self.model(),
                self.cpu_count,
                self.reserved.len(),
                self.peripherals.len(),
                self.peripherals.virtio_total(),
            )),
        }
    }
}

/// Validated 40-byte big-endian Flattened DeviceTree header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FdtHeader {
    totalsize: usize,
    off_dt_struct: usize,
    size_dt_struct: usize,
    off_dt_strings: usize,
    size_dt_strings: usize,
    off_mem_rsvmap: usize,
    version: u32,
    boot_cpuid: u32,
}

impl FdtHeader {
    /// Parses and validates the 40-byte FDT header prefix without requiring the full `totalsize`
    /// payload to be present in `bytes` yet (useful when probing `totalsize` before mapping the
    /// complete blob).
    pub fn parse_prefix(bytes: &[u8]) -> Result<Self, FdtFault> {
        let reader = BigEndianSlice::new(bytes);
        if bytes.len() < FDT_HEADER_BYTES {
            return Err(FdtFault::Truncated);
        }
        let magic = reader.u32_at(0)?;
        if magic != FDT_MAGIC {
            return Err(FdtFault::InvalidMagic);
        }
        let totalsize = reader.u32_at(4)? as usize;
        let off_dt_struct = reader.u32_at(8)? as usize;
        let off_dt_strings = reader.u32_at(12)? as usize;
        let off_mem_rsvmap = reader.u32_at(16)? as usize;
        let version = reader.u32_at(20)?;
        let last_comp_version = reader.u32_at(24)?;
        let boot_cpuid = reader.u32_at(28)?;
        let size_dt_strings = reader.u32_at(32)? as usize;
        let size_dt_struct = reader.u32_at(36)? as usize;

        if version < FDT_MIN_VERSION || last_comp_version > FDT_MIN_VERSION {
            return Err(FdtFault::UnsupportedVersion);
        }
        if totalsize < FDT_HEADER_BYTES {
            return Err(FdtFault::Truncated);
        }
        if !off_dt_struct.is_multiple_of(4)
            || !size_dt_struct.is_multiple_of(4)
            || !off_mem_rsvmap.is_multiple_of(8)
        {
            return Err(FdtFault::UnalignedBlock);
        }
        let struct_end = off_dt_struct
            .checked_add(size_dt_struct)
            .ok_or(FdtFault::InvalidHeader)?;
        let strings_end = off_dt_strings
            .checked_add(size_dt_strings)
            .ok_or(FdtFault::InvalidHeader)?;
        if off_dt_struct < FDT_HEADER_BYTES
            || off_dt_strings < FDT_HEADER_BYTES
            || off_mem_rsvmap < FDT_HEADER_BYTES
            || struct_end > totalsize
            || strings_end > totalsize
            || off_mem_rsvmap > totalsize
        {
            return Err(FdtFault::InvalidHeader);
        }

        Ok(Self {
            totalsize,
            off_dt_struct,
            size_dt_struct,
            off_dt_strings,
            size_dt_strings,
            off_mem_rsvmap,
            version,
            boot_cpuid,
        })
    }

    /// Parses and validates a complete FDT header from `bytes`, ensuring `totalsize <= bytes.len()`.
    pub fn parse(bytes: &[u8]) -> Result<Self, FdtFault> {
        let header = Self::parse_prefix(bytes)?;
        if header.totalsize > bytes.len() {
            return Err(FdtFault::Truncated);
        }
        Ok(header)
    }

    /// Total FDT blob size in bytes declared by the header.
    #[must_use]
    pub const fn totalsize(self) -> usize {
        self.totalsize
    }

    /// FDT specification version (at least 17).
    #[must_use]
    pub const fn version(self) -> u32 {
        self.version
    }

    /// Physical ID of the system's boot CPU.
    #[must_use]
    pub const fn boot_cpuid(self) -> u32 {
        self.boot_cpuid
    }
}

/// Bounds-checked big-endian binary reader over an immutable byte slice.
#[derive(Clone, Copy)]
struct BigEndianSlice<'a> {
    bytes: &'a [u8],
}

impl<'a> BigEndianSlice<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn slice(self, offset: usize, len: usize) -> Result<&'a [u8], FdtFault> {
        let end = offset.checked_add(len).ok_or(FdtFault::Truncated)?;
        self.bytes.get(offset..end).ok_or(FdtFault::Truncated)
    }

    fn u32_at(self, offset: usize) -> Result<u32, FdtFault> {
        let raw = self.slice(offset, 4)?;
        Ok(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn u64_at(self, offset: usize) -> Result<u64, FdtFault> {
        let raw = self.slice(offset, 8)?;
        Ok(u64::from_be_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]))
    }

    fn cstr_at(self, offset: usize) -> Result<(&'a str, usize), FdtFault> {
        let tail = self.bytes.get(offset..).ok_or(FdtFault::Truncated)?;
        let nul = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or(FdtFault::UnterminatedString)?;
        let text = core::str::from_utf8(&tail[..nul]).map_err(|_| FdtFault::MalformedProperty)?;
        Ok((text, nul + 1))
    }
}

/// NUL-separated string-list property (`compatible`) matcher.
#[derive(Clone, Copy)]
struct CompatibleList<'a> {
    raw: &'a [u8],
}

impl<'a> CompatibleList<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }

    fn contains(self, needle: &str) -> bool {
        let target = needle.as_bytes();
        self.raw
            .split(|&b| b == 0)
            .any(|entry| !entry.is_empty() && entry == target)
    }

    fn first_str(self) -> Option<&'a str> {
        let entry = self.raw.split(|&b| b == 0).find(|s| !s.is_empty())?;
        core::str::from_utf8(entry).ok()
    }
}

/// Decodes `(address, size)` pairs from a Devicetree `reg` property using parent cell widths.
#[derive(Clone, Copy)]
struct RegCells<'a> {
    raw: &'a [u8],
    address_cells: u32,
    size_cells: u32,
}

impl<'a> RegCells<'a> {
    const fn new(raw: &'a [u8], address_cells: u32, size_cells: u32) -> Self {
        Self {
            raw,
            address_cells,
            size_cells,
        }
    }

    fn read_cells(reader: BigEndianSlice<'a>, offset: usize, cells: u32) -> Result<u64, FdtFault> {
        match cells {
            0 => Ok(0),
            1 => Ok(u64::from(reader.u32_at(offset)?)),
            2 => reader.u64_at(offset),
            _ => Err(FdtFault::MalformedProperty),
        }
    }

    fn entry_count(self) -> Result<usize, FdtFault> {
        if self.address_cells == 0 || self.address_cells > 2 || self.size_cells > 2 {
            return Err(FdtFault::MalformedProperty);
        }
        let stride_bytes = ((self.address_cells + self.size_cells) as usize) * 4;
        if stride_bytes == 0 || !self.raw.len().is_multiple_of(stride_bytes) {
            return Err(FdtFault::MalformedProperty);
        }
        Ok(self.raw.len() / stride_bytes)
    }

    fn entry_at(self, index: usize) -> Result<Option<PhysicalSpan>, FdtFault> {
        let count = self.entry_count()?;
        if index >= count {
            return Ok(None);
        }
        let stride_bytes = ((self.address_cells + self.size_cells) as usize) * 4;
        let offset = index * stride_bytes;
        let reader = BigEndianSlice::new(self.raw);
        let addr = Self::read_cells(reader, offset, self.address_cells)?;
        let size = Self::read_cells(
            reader,
            offset + (self.address_cells as usize) * 4,
            self.size_cells,
        )?;
        Ok(PhysicalSpan::new(addr, size))
    }
}

/// Decodes 3-cell ARM GIC `interrupts` tuples `(type, number, flags)` into [`IrqLine`].
#[derive(Clone, Copy)]
struct GicIrqCells<'a> {
    raw: &'a [u8],
}

impl<'a> GicIrqCells<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }

    fn irq_at(self, index: usize) -> Option<IrqLine> {
        let offset = index.checked_mul(12)?;
        let reader = BigEndianSlice::new(self.raw);
        let irq_type = reader.u32_at(offset).ok()?;
        let irq_num = reader.u32_at(offset + 4).ok()?;
        match irq_type {
            GIC_IRQ_SPI => Some(IrqLine::new(GIC_SPI_BASE.checked_add(irq_num)?)),
            GIC_IRQ_PPI => Some(IrqLine::new(GIC_PPI_BASE.checked_add(irq_num)?)),
            _ => None,
        }
    }
}

/// Decodes single-cell (`#interrupt-cells = <1>`) RISC-V PLIC interrupt properties.
struct PlicIrqCells<'a> {
    raw: &'a [u8],
}

impl<'a> PlicIrqCells<'a> {
    const fn new(raw: &'a [u8]) -> Self {
        Self { raw }
    }

    fn irq_at(self, index: usize) -> Option<IrqLine> {
        if self.raw.len() != 4 {
            return None;
        }
        let offset = index.checked_mul(4)?;
        let reader = BigEndianSlice::new(self.raw);
        let irq_num = reader.u32_at(offset).ok()?;
        if irq_num == 0 {
            return None;
        }
        Some(IrqLine::new(irq_num))
    }
}

/// Per-depth cell inheritance frame pushed on `FDT_BEGIN_NODE` and popped on `FDT_END_NODE`.
#[derive(Clone, Copy)]
struct CellScope {
    address_cells: u32,
    size_cells: u32,
}

impl CellScope {
    const DEFAULT: Self = Self {
        address_cells: DEFAULT_ADDRESS_CELLS,
        size_cells: DEFAULT_SIZE_CELLS,
    };
}

/// Accumulated properties of the currently open Devicetree node.
#[derive(Clone, Copy)]
struct NodeCapture<'a> {
    depth: usize,
    parent_cells: CellScope,
    compatible: Option<&'a [u8]>,
    device_type: Option<&'a [u8]>,
    status: Option<&'a [u8]>,
    reg: Option<&'a [u8]>,
    interrupts: Option<&'a [u8]>,
    method: Option<&'a [u8]>,
}

impl<'a> NodeCapture<'a> {
    const fn new(depth: usize, parent_cells: CellScope) -> Self {
        Self {
            depth,
            parent_cells,
            compatible: None,
            device_type: None,
            status: None,
            reg: None,
            interrupts: None,
            method: None,
        }
    }

    fn psci_conduit(&self) -> Option<PsciConduit> {
        let compat = CompatibleList::new(self.compatible?);
        if !(compat.contains("arm,psci-0.2") || compat.contains("arm,psci-1.0")) {
            return None;
        }
        match self.method.and_then(|m| CompatibleList::new(m).first_str()) {
            Some("hvc") => Some(PsciConduit::Hvc),
            Some("smc") => Some(PsciConduit::Smc),
            _ => None,
        }
    }

    fn is_disabled(&self) -> bool {
        match self.status.and_then(|s| CompatibleList::new(s).first_str()) {
            None | Some("okay" | "ok") => false,
            Some(_) => true,
        }
    }

    fn is_device_type(&self, expected: &str) -> bool {
        self.device_type
            .is_some_and(|raw| CompatibleList::new(raw).contains(expected))
    }

    fn classify_device(&self) -> Option<DeviceKind> {
        let compat = CompatibleList::new(self.compatible?);
        if compat.contains("arm,pl011") {
            Some(DeviceKind::Pl011Uart)
        } else if compat.contains("arm,cortex-a15-gic") || compat.contains("arm,gic-400") {
            Some(DeviceKind::GicV2)
        } else if compat.contains("arm,armv8-timer") || compat.contains("arm,armv7-timer") {
            Some(DeviceKind::ArmGenericTimer)
        } else if compat.contains("virtio,mmio") {
            Some(DeviceKind::VirtioMmio)
        } else if compat.contains("brcm,bcm2835-gpio")
            || compat.contains("brcm,bcm2711-gpio")
            || compat.contains("raspberrypi,rp1-gpio")
        {
            Some(DeviceKind::BcmGpio)
        } else if compat.contains("brcm,bcm2835-mbox") {
            Some(DeviceKind::BcmMailbox)
        } else if compat.contains("brcm,bcm2835-dma") || compat.contains("brcm,bcm2711-dma") {
            Some(DeviceKind::BcmDma)
        } else if compat.contains("brcm,bcm2711-emmc2")
            || compat.contains("brcm,bcm2835-sdhci")
            || compat.contains("brcm,bcm2835-sdhost")
            || compat.contains("arasan,sdhci-8.9a")
        {
            Some(DeviceKind::BcmEmmc)
        } else if compat.contains("ns16550a")
            || compat.contains("ns16550")
            || compat.contains("snps,dw-apb-uart")
        {
            Some(DeviceKind::Ns16550Uart)
        } else if compat.contains("riscv,plic0") || compat.contains("sifive,plic-1.0.0") {
            Some(DeviceKind::RiscvPlic)
        } else if compat.contains("riscv,clint0") || compat.contains("sifive,clint0") {
            Some(DeviceKind::RiscvClint)
        } else {
            None
        }
    }
}

/// Mutable accumulation state used strictly inside [`FdtBlob::discover`].
struct DiscoveryDraft<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize> {
    model: BoardLabel,
    cpu_count: u16,
    ram: SpanList<MAX_RAM>,
    reserved: SpanList<MAX_RESV>,
    peripherals: PeripheralList<MAX_DEVS>,
    psci_conduit: Option<PsciConduit>,
}

impl<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize>
    DiscoveryDraft<MAX_RAM, MAX_RESV, MAX_DEVS>
{
    const fn new() -> Self {
        Self {
            model: BoardLabel::empty(),
            cpu_count: 0,
            ram: SpanList::new(),
            reserved: SpanList::new(),
            peripherals: PeripheralList::new(),
            psci_conduit: None,
        }
    }

    fn absorb_node(&mut self, node: NodeCapture<'_>) -> Result<(), FdtFault> {
        if node.depth == 0 && self.model.is_empty() {
            if let Some(compat) = node
                .compatible
                .and_then(|c| CompatibleList::new(c).first_str())
            {
                self.model = BoardLabel::from_str_truncating(compat);
            }
        }
        if node.is_disabled() {
            return Ok(());
        }
        if self.psci_conduit.is_none() {
            if let Some(conduit) = node.psci_conduit() {
                self.psci_conduit = Some(conduit);
            }
        }
        if node.is_device_type("cpu") {
            self.cpu_count = self.cpu_count.saturating_add(1);
        }
        if node.is_device_type("memory") {
            if let Some(raw_reg) = node.reg {
                let cells = RegCells::new(
                    raw_reg,
                    node.parent_cells.address_cells,
                    node.parent_cells.size_cells,
                );
                for idx in 0..cells.entry_count()? {
                    if let Some(span) = cells.entry_at(idx)? {
                        self.ram.push(span)?;
                    }
                }
            }
        }
        if let Some(kind) = node.classify_device() {
            let (mmio, secondary_mmio) = match node.reg {
                Some(raw_reg) => {
                    let cells = RegCells::new(
                        raw_reg,
                        node.parent_cells.address_cells,
                        node.parent_cells.size_cells,
                    );
                    (cells.entry_at(0)?, cells.entry_at(1)?)
                }
                None => (None, None),
            };
            let irq = match (kind, node.interrupts) {
                (DeviceKind::ArmGenericTimer, Some(raw_irq)) => {
                    // ARM Generic Timer interrupts: [0]=sec-phys, [1]=non-sec-phys (CNTP), [2]=virt, [3]=hyp
                    GicIrqCells::new(raw_irq)
                        .irq_at(1)
                        .or_else(|| GicIrqCells::new(raw_irq).irq_at(0))
                }
                (_, Some(raw_irq)) => GicIrqCells::new(raw_irq)
                    .irq_at(0)
                    .or_else(|| PlicIrqCells::new(raw_irq).irq_at(0)),
                (_, None) => None,
            };
            self.peripherals
                .record(PeripheralEntry::new(kind, mmio, secondary_mmio, irq))?;
        }
        Ok(())
    }

    const fn finish(self) -> BoardInventory<MAX_RAM, MAX_RESV, MAX_DEVS> {
        BoardInventory::with_psci(
            self.model,
            self.cpu_count,
            self.ram,
            self.reserved,
            self.peripherals,
            self.psci_conduit,
        )
    }
}

/// Validated Flattened DeviceTree binary blob ready for zero-allocation discovery.
#[derive(Clone, Copy)]
pub struct FdtBlob<'a> {
    bytes: &'a [u8],
    header: FdtHeader,
}

impl<'a> FdtBlob<'a> {
    const fn from_parts(bytes: &'a [u8], header: FdtHeader) -> Self {
        Self { bytes, header }
    }

    /// Validates the FDT header and returns a [`FdtBlob`] bounded strictly to `header.totalsize()`.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, FdtFault> {
        let header = FdtHeader::parse(bytes)?;
        let bounded = &bytes[..header.totalsize()];
        Ok(Self::from_parts(bounded, header))
    }

    /// Validated FDT header metadata.
    #[must_use]
    pub const fn header(self) -> FdtHeader {
        self.header
    }

    /// Raw bytes bounded to `header.totalsize()`.
    #[must_use]
    pub const fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// Walks `/memreserve/` and the FDT structure block to produce a [`BoardInventory`].
    pub fn discover<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize>(
        self,
    ) -> Result<BoardInventory<MAX_RAM, MAX_RESV, MAX_DEVS>, FdtFault> {
        let mut draft = DiscoveryDraft::<MAX_RAM, MAX_RESV, MAX_DEVS>::new();
        self.scan_mem_reservations(&mut draft)?;
        self.scan_structure_block(&mut draft)?;
        Ok(draft.finish())
    }

    fn scan_mem_reservations<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize>(
        self,
        draft: &mut DiscoveryDraft<MAX_RAM, MAX_RESV, MAX_DEVS>,
    ) -> Result<(), FdtFault> {
        let reader = BigEndianSlice::new(self.bytes);
        let mut offset = self.header.off_mem_rsvmap;
        while offset + 16 <= self.header.totalsize {
            let addr = reader.u64_at(offset)?;
            let size = reader.u64_at(offset + 8)?;
            if addr == 0 && size == 0 {
                return Ok(());
            }
            if let Some(span) = PhysicalSpan::new(addr, size) {
                draft.reserved.push(span)?;
            }
            offset += 16;
        }
        Err(FdtFault::Truncated)
    }

    fn scan_structure_block<const MAX_RAM: usize, const MAX_RESV: usize, const MAX_DEVS: usize>(
        self,
        draft: &mut DiscoveryDraft<MAX_RAM, MAX_RESV, MAX_DEVS>,
    ) -> Result<(), FdtFault> {
        let struct_slice = BigEndianSlice::new(
            &self.bytes
                [self.header.off_dt_struct..self.header.off_dt_struct + self.header.size_dt_struct],
        );
        let strings_slice = BigEndianSlice::new(
            &self.bytes[self.header.off_dt_strings
                ..self.header.off_dt_strings + self.header.size_dt_strings],
        );

        let mut cursor = 0_usize;
        let mut depth = 0_usize;
        let mut scopes = [CellScope::DEFAULT; MAX_FDT_DEPTH];
        let mut nodes: [Option<NodeCapture<'a>>; MAX_FDT_DEPTH] = [None; MAX_FDT_DEPTH];

        while cursor < self.header.size_dt_struct {
            let token = struct_slice.u32_at(cursor)?;
            cursor += 4;
            match token {
                FDT_BEGIN_NODE => {
                    if depth >= MAX_FDT_DEPTH {
                        return Err(FdtFault::DepthExceeded);
                    }
                    let (_name, name_len_with_nul) = struct_slice.cstr_at(cursor)?;
                    cursor = align_up_4(cursor + name_len_with_nul)?;
                    let parent_cells = if depth == 0 {
                        CellScope::DEFAULT
                    } else {
                        scopes[depth - 1]
                    };
                    scopes[depth] = CellScope::DEFAULT;
                    nodes[depth] = Some(NodeCapture::new(depth, parent_cells));
                    depth += 1;
                }
                FDT_END_NODE => {
                    if depth == 0 {
                        return Err(FdtFault::UnbalancedNode);
                    }
                    depth -= 1;
                    if let Some(finished) = nodes[depth].take() {
                        draft.absorb_node(finished)?;
                    }
                }
                FDT_PROP => {
                    if depth == 0 {
                        return Err(FdtFault::UnbalancedNode);
                    }
                    let len = struct_slice.u32_at(cursor)? as usize;
                    let nameoff = struct_slice.u32_at(cursor + 4)? as usize;
                    cursor += 8;
                    let value = struct_slice.slice(cursor, len)?;
                    cursor = align_up_4(cursor + len)?;
                    let (prop_name, _) = strings_slice.cstr_at(nameoff)?;
                    let idx = depth - 1;
                    if let Some(current) = nodes[idx].as_mut() {
                        match prop_name {
                            "#address-cells" => {
                                if value.len() != 4 {
                                    return Err(FdtFault::MalformedProperty);
                                }
                                scopes[idx].address_cells =
                                    u32::from_be_bytes([value[0], value[1], value[2], value[3]]);
                            }
                            "#size-cells" => {
                                if value.len() != 4 {
                                    return Err(FdtFault::MalformedProperty);
                                }
                                scopes[idx].size_cells =
                                    u32::from_be_bytes([value[0], value[1], value[2], value[3]]);
                            }
                            "model" if idx == 0 => {
                                if let Some(text) = CompatibleList::new(value).first_str() {
                                    draft.model = BoardLabel::from_str_truncating(text);
                                }
                            }
                            "compatible" => current.compatible = Some(value),
                            "device_type" => current.device_type = Some(value),
                            "status" => current.status = Some(value),
                            "reg" => current.reg = Some(value),
                            "interrupts" => current.interrupts = Some(value),
                            "method" => current.method = Some(value),
                            _ => {}
                        }
                    }
                }
                FDT_NOP => {}
                FDT_END => {
                    if depth != 0 {
                        return Err(FdtFault::UnbalancedNode);
                    }
                    return Ok(());
                }
                _ => return Err(FdtFault::UnexpectedToken),
            }
        }
        Err(FdtFault::UnexpectedToken)
    }
}

const fn align_up_4(offset: usize) -> Result<usize, FdtFault> {
    match offset.checked_add(3) {
        Some(sum) => Ok(sum & !3),
        None => Err(FdtFault::Truncated),
    }
}

/// Hardware-inversion contract for discovering board memory and peripherals at boot.
pub trait DeviceTree {
    /// Discovers board topology into an immutable [`BoardInventory`].
    fn discover(&self) -> Result<BoardInventory, FdtFault>;
}

/// Primary [`DeviceTree`] implementation parsing a raw big-endian Flattened DeviceTree slice.
#[derive(Clone, Copy)]
pub struct FdtDeviceTree<'a> {
    bytes: &'a [u8],
}

impl<'a> FdtDeviceTree<'a> {
    /// Code-free primary constructor binding raw FDT `bytes`.
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }
}

impl DeviceTree for FdtDeviceTree<'_> {
    fn discover(&self) -> Result<BoardInventory, FdtFault> {
        FdtBlob::parse(self.bytes)?.discover()
    }
}

/// Decorator around [`DeviceTree`] enforcing minimum usable RAM and at least one CPU.
#[derive(Clone, Copy)]
pub struct BoundedDeviceTree<D> {
    min_ram_bytes: u64,
    origin: D,
}

impl<D> BoundedDeviceTree<D> {
    /// Code-free primary constructor wrapping `origin` with a `min_ram_bytes` floor.
    #[must_use]
    pub const fn new(min_ram_bytes: u64, origin: D) -> Self {
        Self {
            min_ram_bytes,
            origin,
        }
    }
}

impl<D: DeviceTree> DeviceTree for BoundedDeviceTree<D> {
    fn discover(&self) -> Result<BoardInventory, FdtFault> {
        let board = self.origin.discover()?;
        if board.total_ram_bytes() < self.min_ram_bytes {
            return Err(FdtFault::InsufficientMemory);
        }
        if board.cpu_count() == 0 {
            return Err(FdtFault::NoCpusDiscovered);
        }
        Ok(board)
    }
}

/// Decorator around [`DeviceTree`] recording the FDT blob's own physical footprint in
/// [`BoardInventory::reserved`] so frame allocators never overwrite the live DTB.
#[derive(Clone, Copy)]
pub struct ReservedBlobDeviceTree<D> {
    blob_span: PhysicalSpan,
    origin: D,
}

impl<D> ReservedBlobDeviceTree<D> {
    /// Code-free primary constructor wrapping `origin` with the DTB's physical `blob_span`.
    #[must_use]
    pub const fn new(blob_span: PhysicalSpan, origin: D) -> Self {
        Self { blob_span, origin }
    }
}

impl<D: DeviceTree> DeviceTree for ReservedBlobDeviceTree<D> {
    fn discover(&self) -> Result<BoardInventory, FdtFault> {
        self.origin.discover()?.with_reserved(self.blob_span)
    }
}

/// Envelope composing [`ReservedBlobDeviceTree`] + [`BoundedDeviceTree`] + [`FdtDeviceTree`].
#[derive(Clone, Copy)]
pub struct SafeDeviceTree<'a> {
    inner: ReservedBlobDeviceTree<BoundedDeviceTree<FdtDeviceTree<'a>>>,
}

impl<'a> SafeDeviceTree<'a> {
    const fn from_inner(
        inner: ReservedBlobDeviceTree<BoundedDeviceTree<FdtDeviceTree<'a>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor protecting `blob_span` and enforcing `min_ram_bytes` over `bytes`.
    #[must_use]
    pub const fn new(blob_span: PhysicalSpan, min_ram_bytes: u64, bytes: &'a [u8]) -> Self {
        Self::from_inner(ReservedBlobDeviceTree::new(
            blob_span,
            BoundedDeviceTree::new(min_ram_bytes, FdtDeviceTree::new(bytes)),
        ))
    }
}

impl DeviceTree for SafeDeviceTree<'_> {
    fn discover(&self) -> Result<BoardInventory, FdtFault> {
        self.inner.discover()
    }
}

/// First-class deterministic fake [`DeviceTree`] for host unit and integration tests.
#[derive(Clone, Copy)]
pub struct FakeDeviceTree {
    outcome: Result<BoardInventory, FdtFault>,
}

impl FakeDeviceTree {
    /// Code-free primary constructor returning a fixed `outcome`.
    #[must_use]
    pub const fn from_outcome(outcome: Result<BoardInventory, FdtFault>) -> Self {
        Self { outcome }
    }

    /// Secondary constructor returning `Ok(inventory)`.
    #[must_use]
    pub const fn yielding(inventory: BoardInventory) -> Self {
        Self::from_outcome(Ok(inventory))
    }

    /// Secondary constructor returning `Err(fault)`.
    #[must_use]
    pub const fn failing(fault: FdtFault) -> Self {
        Self::from_outcome(Err(fault))
    }
}

impl DeviceTree for FakeDeviceTree {
    fn discover(&self) -> Result<BoardInventory, FdtFault> {
        self.outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;

    /// Minimal fixed-buffer FDT v17 builder for deterministic unit tests (no heap allocation).
    struct FakeFdt {
        rsvmap: [u8; 64],
        rsvmap_len: usize,
        struct_buf: [u8; 2048],
        struct_len: usize,
        strings_buf: [u8; 512],
        strings_len: usize,
    }

    impl FakeFdt {
        const fn new() -> Self {
            Self {
                rsvmap: [0; 64],
                rsvmap_len: 0,
                struct_buf: [0; 2048],
                struct_len: 0,
                strings_buf: [0; 512],
                strings_len: 0,
            }
        }

        fn push_rsv(&mut self, addr: u64, size: u64) {
            self.rsvmap[self.rsvmap_len..self.rsvmap_len + 8].copy_from_slice(&addr.to_be_bytes());
            self.rsvmap[self.rsvmap_len + 8..self.rsvmap_len + 16]
                .copy_from_slice(&size.to_be_bytes());
            self.rsvmap_len += 16;
        }

        fn push_u32(&mut self, val: u32) {
            self.struct_buf[self.struct_len..self.struct_len + 4]
                .copy_from_slice(&val.to_be_bytes());
            self.struct_len += 4;
        }

        fn push_padded(&mut self, data: &[u8]) {
            self.struct_buf[self.struct_len..self.struct_len + data.len()].copy_from_slice(data);
            self.struct_len += data.len();
            while !self.struct_len.is_multiple_of(4) {
                self.struct_buf[self.struct_len] = 0;
                self.struct_len += 1;
            }
        }

        fn intern_string(&mut self, name: &str) -> u32 {
            let offset = self.strings_len as u32;
            let bytes = name.as_bytes();
            self.strings_buf[self.strings_len..self.strings_len + bytes.len()]
                .copy_from_slice(bytes);
            self.strings_len += bytes.len();
            self.strings_buf[self.strings_len] = 0;
            self.strings_len += 1;
            offset
        }

        fn begin_node(&mut self, name: &str) {
            self.push_u32(FDT_BEGIN_NODE);
            let mut buf = [0_u8; 64];
            let b = name.as_bytes();
            buf[..b.len()].copy_from_slice(b);
            buf[b.len()] = 0;
            self.push_padded(&buf[..b.len() + 1]);
        }

        fn end_node(&mut self) {
            self.push_u32(FDT_END_NODE);
        }

        fn prop_bytes(&mut self, name: &str, value: &[u8]) {
            let nameoff = self.intern_string(name);
            self.push_u32(FDT_PROP);
            self.push_u32(value.len() as u32);
            self.push_u32(nameoff);
            self.push_padded(value);
        }

        fn prop_u32(&mut self, name: &str, val: u32) {
            self.prop_bytes(name, &val.to_be_bytes());
        }

        fn prop_u32_list(&mut self, name: &str, vals: &[u32]) {
            let mut raw = [0_u8; 64];
            for (i, v) in vals.iter().enumerate() {
                raw[i * 4..(i + 1) * 4].copy_from_slice(&v.to_be_bytes());
            }
            self.prop_bytes(name, &raw[..vals.len() * 4]);
        }

        fn build(&mut self, out: &mut [u8; 3072]) -> usize {
            self.push_rsv(0, 0);
            self.push_u32(FDT_END);

            let off_rsv = 48_usize; // 8-byte aligned >= 40
            let off_struct = off_rsv + self.rsvmap_len;
            let off_strings = off_struct + self.struct_len;
            let totalsize = off_strings + self.strings_len;

            out[0..4].copy_from_slice(&FDT_MAGIC.to_be_bytes());
            out[4..8].copy_from_slice(&(totalsize as u32).to_be_bytes());
            out[8..12].copy_from_slice(&(off_struct as u32).to_be_bytes());
            out[12..16].copy_from_slice(&(off_strings as u32).to_be_bytes());
            out[16..20].copy_from_slice(&(off_rsv as u32).to_be_bytes());
            out[20..24].copy_from_slice(&17_u32.to_be_bytes());
            out[24..28].copy_from_slice(&16_u32.to_be_bytes());
            out[28..32].copy_from_slice(&0_u32.to_be_bytes());
            out[32..36].copy_from_slice(&(self.strings_len as u32).to_be_bytes());
            out[36..40].copy_from_slice(&(self.struct_len as u32).to_be_bytes());

            out[off_rsv..off_rsv + self.rsvmap_len]
                .copy_from_slice(&self.rsvmap[..self.rsvmap_len]);
            out[off_struct..off_struct + self.struct_len]
                .copy_from_slice(&self.struct_buf[..self.struct_len]);
            out[off_strings..off_strings + self.strings_len]
                .copy_from_slice(&self.strings_buf[..self.strings_len]);
            totalsize
        }
    }

    fn build_qemu_virt_sample(buf: &mut [u8; 3072]) -> usize {
        let mut b = FakeFdt::new();
        b.push_rsv(0x4000_0000, 0x0000_2000);
        b.begin_node("");
        b.prop_bytes("compatible", b"linux,dummy-virt\0");
        b.prop_u32("#address-cells", 2);
        b.prop_u32("#size-cells", 2);

        b.begin_node("cpus");
        b.prop_u32("#address-cells", 1);
        b.prop_u32("#size-cells", 0);
        for cpu in ["cpu@0", "cpu@1", "cpu@2", "cpu@3"] {
            b.begin_node(cpu);
            b.prop_bytes("device_type", b"cpu\0");
            b.end_node();
        }
        b.end_node();

        b.begin_node("memory@40000000");
        b.prop_bytes("device_type", b"memory\0");
        b.prop_u32_list("reg", &[0, 0x4000_0000, 0, 0x0800_0000]);
        b.end_node();

        b.begin_node("intc@8000000");
        b.prop_bytes("compatible", b"arm,cortex-a15-gic\0");
        b.prop_u32_list(
            "reg",
            &[0, 0x0800_0000, 0, 0x10000, 0, 0x0801_0000, 0, 0x10000],
        );
        b.end_node();

        b.begin_node("pl011@9000000");
        b.prop_bytes("compatible", b"arm,pl011\0arm,primecell\0");
        b.prop_u32_list("reg", &[0, 0x0900_0000, 0, 0x1000]);
        b.prop_u32_list("interrupts", &[0, 1, 4]);
        b.end_node();

        b.begin_node("timer");
        b.prop_bytes("compatible", b"arm,armv8-timer\0");
        b.prop_u32_list(
            "interrupts",
            &[1, 13, 0x104, 1, 14, 0x104, 1, 11, 0x104, 1, 10, 0x104],
        );
        b.end_node();

        b.begin_node("virtio_mmio@a000000");
        b.prop_bytes("compatible", b"virtio,mmio\0");
        b.prop_u32_list("reg", &[0, 0x0a00_0000, 0, 0x200]);
        b.prop_u32_list("interrupts", &[0, 16, 1]);
        b.end_node();

        b.end_node();
        b.build(buf)
    }

    #[test]
    fn fdt_discovers_qemu_virt_memory_cpus_uart_gic_timer_and_virtio() {
        let mut buf = [0_u8; 3072];
        let len = build_qemu_virt_sample(&mut buf);
        let blob_span = PhysicalSpan::new(0x4000_0000, len as u64).unwrap();
        let tree = SafeDeviceTree::new(blob_span, 16 * 1024 * 1024, &buf[..len]);
        let board = tree.discover().expect("valid qemu virt FDT must parse");

        assert_eq!(board.model(), "linux,dummy-virt");
        assert_eq!(board.cpu_count(), 4);
        assert_eq!(
            board.primary_ram(),
            PhysicalSpan::new(0x4000_0000, 0x0800_0000)
        );
        assert_eq!(board.total_ram_bytes(), 128 * 1024 * 1024);
        assert_eq!(board.reserved().len(), 2);

        let uart = board.first_device(DeviceKind::Pl011Uart).unwrap();
        assert_eq!(uart.mmio(), PhysicalSpan::new(0x0900_0000, 0x1000));
        assert_eq!(uart.irq(), Some(IrqLine::new(33)));

        let gic = board.first_device(DeviceKind::GicV2).unwrap();
        assert_eq!(gic.mmio(), PhysicalSpan::new(0x0800_0000, 0x10000));
        assert_eq!(
            gic.secondary_mmio(),
            PhysicalSpan::new(0x0801_0000, 0x10000)
        );

        let timer = board.first_device(DeviceKind::ArmGenericTimer).unwrap();
        assert_eq!(timer.irq(), Some(IrqLine::new(30)));

        assert_eq!(board.peripherals().virtio_total(), 1);
        assert!(!board.is_ram_usable(PhysicalSpan::new(0x4000_0000, 0x1000).unwrap()));
        assert!(board.is_ram_usable(PhysicalSpan::new(0x4020_0000, 0x10000).unwrap()));

        let mut console = FakeConsole::<256>::new();
        board.announce(&mut console);
        let output = console.text().expect("valid UTF-8 console output");
        assert!(output.contains("Board 'linux,dummy-virt'"));
        assert!(output.contains("CPUs=4"));
        assert!(output.contains("128 MiB"));
    }

    #[test]
    fn fdt_rejects_bad_magic_truncation_version_and_insufficient_memory() {
        let mut buf = [0_u8; 3072];
        let len = build_qemu_virt_sample(&mut buf);

        assert_eq!(FdtBlob::parse(&buf[..16]).err(), Some(FdtFault::Truncated));

        let mut bad_magic = buf;
        bad_magic[0] = 0x00;
        assert_eq!(
            FdtBlob::parse(&bad_magic[..len]).err(),
            Some(FdtFault::InvalidMagic)
        );

        let mut bad_ver = buf;
        bad_ver[20..24].copy_from_slice(&16_u32.to_be_bytes());
        assert_eq!(
            FdtBlob::parse(&bad_ver[..len]).err(),
            Some(FdtFault::UnsupportedVersion)
        );

        let bounded = BoundedDeviceTree::new(256 * 1024 * 1024, FdtDeviceTree::new(&buf[..len]));
        assert_eq!(bounded.discover(), Err(FdtFault::InsufficientMemory));

        let fake_fail = FakeDeviceTree::failing(FdtFault::NoCpusDiscovered);
        assert_eq!(fake_fail.discover(), Err(FdtFault::NoCpusDiscovered));
    }

    #[test]
    fn physical_span_enforces_bounds_alignment_and_overlap_checks() {
        assert!(PhysicalSpan::new(0x4000_0000, 0).is_none());
        assert!(PhysicalSpan::new(u64::MAX - 8, 16).is_none());

        let ram = PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap();
        let slice = PhysicalSpan::new(0x4020_0000, 0x10000).unwrap();
        assert!(ram.contains(slice));
        assert!(ram.overlaps(slice));
        assert_eq!(slice.to_frame_span().unwrap().count(), 16);
        assert!(PhysicalSpan::new(0x4020_0000, 0x200)
            .unwrap()
            .to_frame_span()
            .is_none());
    }

    #[test]
    fn fdt_skips_disabled_devices_handles_nested_cell_widths_and_displaces_virtio_for_core_devices()
    {
        let mut b = FakeFdt::new();
        b.begin_node("");
        b.prop_bytes("model", b"Raspberry Pi 4 Model B\0");
        b.prop_u32("#address-cells", 2);
        b.prop_u32("#size-cells", 2);

        b.begin_node("cpus");
        b.begin_node("cpu@0");
        b.prop_bytes("device_type", b"cpu\0");
        b.end_node();
        b.end_node();

        b.begin_node("memory@0");
        b.prop_bytes("device_type", b"memory\0");
        // First entry zero-sized (ignored), second entry valid 64 MiB
        b.prop_u32_list("reg", &[0, 0x0, 0, 0x0, 0, 0x0000_0000, 0, 0x0400_0000]);
        b.end_node();

        // 10 virtio_mmio nodes exceeding DEFAULT_MAX_PERIPHERALS (8) before core devices:
        for i in 0..10_u32 {
            b.begin_node("virtio_mmio");
            b.prop_bytes("compatible", b"virtio,mmio\0");
            b.prop_u32_list("reg", &[0, 0x0a00_0000 + i * 0x200, 0, 0x200]);
            b.end_node();
        }

        // Nested 1-cell/1-cell SoC bus with a disabled UART followed by an enabled UART:
        b.begin_node("soc");
        b.prop_u32("#address-cells", 1);
        b.prop_u32("#size-cells", 1);

        b.begin_node("serial@fe201000");
        b.prop_bytes("compatible", b"arm,pl011\0");
        b.prop_bytes("status", b"disabled\0");
        b.prop_u32_list("reg", &[0xfe20_1000, 0x1000]);
        b.prop_u32_list("interrupts", &[0, 121, 4]);
        b.end_node();

        b.begin_node("serial@fe201400");
        b.prop_bytes("compatible", b"arm,pl011\0");
        b.prop_bytes("status", b"okay\0");
        b.prop_u32_list("reg", &[0xfe20_1400, 0x1000]);
        b.prop_u32_list("interrupts", &[0, 122, 4]);
        b.end_node();

        b.end_node();
        b.end_node();

        let mut buf = [0_u8; 3072];
        let len = b.build(&mut buf);
        let board = FdtDeviceTree::new(&buf[..len])
            .discover()
            .expect("nested FDT with disabled UART and virtio burst must parse");

        assert_eq!(board.model(), "Raspberry Pi 4 Model B");
        assert_eq!(board.total_ram_bytes(), 64 * 1024 * 1024);
        assert_eq!(board.peripherals().virtio_total(), 10);
        assert_eq!(
            board.virtio_span(),
            PhysicalSpan::new(0x0a00_0000, 10 * 0x200)
        );

        let uart = board.first_device(DeviceKind::Pl011Uart).unwrap();
        assert_eq!(uart.mmio(), PhysicalSpan::new(0xfe20_1400, 0x1000));
        assert_eq!(uart.irq(), Some(IrqLine::new(32 + 122)));
    }

    #[test]
    fn fdt_discovers_raspberry_pi_gpio_mailbox_dma_and_emmc_peripherals() {
        let mut b = FakeFdt::new();
        b.begin_node("");
        b.prop_bytes("model", b"Raspberry Pi 4 Model B Rev 1.4\0");
        b.prop_u32("#address-cells", 2);
        b.prop_u32("#size-cells", 1);

        b.begin_node("cpus");
        for _ in 0..4 {
            b.begin_node("cpu");
            b.prop_bytes("device_type", b"cpu\0");
            b.end_node();
        }
        b.end_node();

        b.begin_node("memory@0");
        b.prop_bytes("device_type", b"memory\0");
        b.prop_u32_list("reg", &[0, 0x0000_0000, 0x3b40_0000]);
        b.end_node();

        b.begin_node("timer");
        b.prop_bytes("compatible", b"arm,armv8-timer\0");
        b.prop_u32_list("interrupts", &[1, 13, 0xf08, 1, 14, 0xf08]);
        b.end_node();

        b.begin_node("soc");
        b.prop_u32("#address-cells", 1);
        b.prop_u32("#size-cells", 1);

        b.begin_node("interrupt-controller@ff841000");
        b.prop_bytes("compatible", b"arm,gic-400\0");
        b.prop_u32_list("reg", &[0xff84_1000, 0x1000, 0xff84_2000, 0x2000]);
        b.end_node();

        b.begin_node("serial@fe201000");
        b.prop_bytes("compatible", b"arm,pl011\0");
        b.prop_u32_list("reg", &[0xfe20_1000, 0x1000]);
        b.prop_u32_list("interrupts", &[0, 121, 4]);
        b.end_node();

        b.begin_node("gpio@fe200000");
        b.prop_bytes("compatible", b"brcm,bcm2711-gpio\0");
        b.prop_u32_list("reg", &[0xfe20_0000, 0xf4]);
        b.end_node();

        b.begin_node("mailbox@fe00b880");
        b.prop_bytes("compatible", b"brcm,bcm2835-mbox\0");
        b.prop_u32_list("reg", &[0xfe00_b880, 0x40]);
        b.prop_u32_list("interrupts", &[0, 33, 4]);
        b.end_node();

        b.begin_node("dma@fe007000");
        b.prop_bytes("compatible", b"brcm,bcm2711-dma\0");
        b.prop_u32_list("reg", &[0xfe00_7000, 0x1000]);
        b.prop_u32_list("interrupts", &[0, 80, 4]);
        b.end_node();

        b.begin_node("emmc2@fe340000");
        b.prop_bytes("compatible", b"brcm,bcm2711-emmc2\0");
        b.prop_u32_list("reg", &[0xfe34_0000, 0x100]);
        b.prop_u32_list("interrupts", &[0, 126, 4]);
        b.end_node();

        b.end_node();
        b.end_node();

        let mut buf = [0_u8; 3072];
        let len = b.build(&mut buf);
        let board = FdtDeviceTree::new(&buf[..len])
            .discover()
            .expect("Raspberry Pi 4 FDT must parse cleanly");

        assert_eq!(board.model(), "Raspberry Pi 4 Model B Rev 1.4");
        assert_eq!(board.cpu_count(), 4);
        assert_eq!(
            board.first_device(DeviceKind::BcmGpio).unwrap().mmio(),
            PhysicalSpan::new(0xfe20_0000, 0xf4)
        );
        assert_eq!(
            board.first_device(DeviceKind::BcmMailbox).unwrap().mmio(),
            PhysicalSpan::new(0xfe00_b880, 0x40)
        );
        assert_eq!(
            board.first_device(DeviceKind::BcmDma).unwrap().mmio(),
            PhysicalSpan::new(0xfe00_7000, 0x1000)
        );
        assert_eq!(
            board.first_device(DeviceKind::BcmEmmc).unwrap().mmio(),
            PhysicalSpan::new(0xfe34_0000, 0x100)
        );
        assert_eq!(
            board.first_device(DeviceKind::BcmEmmc).unwrap().irq(),
            Some(IrqLine::new(32 + 126))
        );
    }

    #[test]
    fn discovers_riscv64_qemu_virt_uart_plic_clint_and_virtio_devices() {
        let mut b = FakeFdt::new();
        b.begin_node("");
        b.prop_bytes("model", b"riscv-virtio,qemu\0");
        b.prop_u32("#address-cells", 2);
        b.prop_u32("#size-cells", 2);

        b.begin_node("cpus");
        b.begin_node("cpu@0");
        b.prop_bytes("device_type", b"cpu\0");
        b.prop_bytes("compatible", b"riscv\0");
        b.end_node();
        b.begin_node("cpu@1");
        b.prop_bytes("device_type", b"cpu\0");
        b.prop_bytes("compatible", b"riscv\0");
        b.end_node();
        b.end_node();

        b.begin_node("memory@80000000");
        b.prop_bytes("device_type", b"memory\0");
        b.prop_u32_list("reg", &[0, 0x8000_0000, 0, 0x0800_0000]);
        b.end_node();

        b.begin_node("soc");
        b.prop_u32("#address-cells", 2);
        b.prop_u32("#size-cells", 2);

        b.begin_node("serial@10000000");
        b.prop_bytes("compatible", b"ns16550a\0");
        b.prop_u32_list("reg", &[0, 0x1000_0000, 0, 0x100]);
        b.prop_u32_list("interrupts", &[10]);
        b.end_node();

        b.begin_node("plic@c000000");
        b.prop_bytes("compatible", b"sifive,plic-1.0.0\0riscv,plic0\0");
        b.prop_u32_list("reg", &[0, 0x0c00_0000, 0, 0x0060_0000]);
        b.end_node();

        b.begin_node("clint@2000000");
        b.prop_bytes("compatible", b"sifive,clint0\0riscv,clint0\0");
        b.prop_u32_list("reg", &[0, 0x0200_0000, 0, 0x1_0000]);
        b.end_node();

        b.begin_node("virtio_mmio@10001000");
        b.prop_bytes("compatible", b"virtio,mmio\0");
        b.prop_u32_list("reg", &[0, 0x1000_1000, 0, 0x1000]);
        b.prop_u32_list("interrupts", &[1]);
        b.end_node();

        b.end_node();
        b.end_node();

        let mut buf = [0_u8; 3072];
        let len = b.build(&mut buf);
        let board = FdtDeviceTree::new(&buf[..len])
            .discover()
            .expect("RISC-V QEMU virt FDT must parse cleanly");

        assert_eq!(board.model(), "riscv-virtio,qemu");
        assert_eq!(board.cpu_count(), 2);
        assert_eq!(
            board.first_device(DeviceKind::Ns16550Uart).unwrap().mmio(),
            PhysicalSpan::new(0x1000_0000, 0x100)
        );
        assert_eq!(
            board.first_device(DeviceKind::Ns16550Uart).unwrap().irq(),
            Some(IrqLine::new(10))
        );
        assert_eq!(
            board.first_device(DeviceKind::RiscvPlic).unwrap().mmio(),
            PhysicalSpan::new(0x0c00_0000, 0x0060_0000)
        );
        assert_eq!(
            board.first_device(DeviceKind::RiscvClint).unwrap().mmio(),
            PhysicalSpan::new(0x0200_0000, 0x1_0000)
        );
        assert_eq!(
            board.first_device(DeviceKind::VirtioMmio).unwrap().irq(),
            Some(IrqLine::new(1))
        );
    }

    #[test]
    fn fdt_discovers_psci_v02_hvc_and_smc_conduits_without_legacy_v01() {
        for (compat, method, expected) in [
            (
                b"arm,psci-0.2\0arm,psci\0".as_slice(),
                b"hvc\0".as_slice(),
                Some(PsciConduit::Hvc),
            ),
            (
                b"arm,psci-1.0\0arm,psci-0.2\0".as_slice(),
                b"smc\0".as_slice(),
                Some(PsciConduit::Smc),
            ),
            (b"arm,psci\0".as_slice(), b"hvc\0".as_slice(), None),
        ] {
            let mut b = FakeFdt::new();
            b.begin_node("");
            b.prop_u32("#address-cells", 2);
            b.prop_u32("#size-cells", 2);
            b.begin_node("psci");
            b.prop_bytes("compatible", compat);
            b.prop_bytes("method", method);
            b.end_node();
            b.end_node();

            let mut buf = [0_u8; 3072];
            let len = b.build(&mut buf);
            let board = FdtDeviceTree::new(&buf[..len])
                .discover()
                .expect("PSCI FDT must parse cleanly");
            assert_eq!(board.psci_conduit(), expected);
        }
    }
}
