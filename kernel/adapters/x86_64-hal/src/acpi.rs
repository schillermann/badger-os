//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap x86_64 ACPI table discovery
//! (`RSDP v2 -> XSDT -> MADT / DMAR / IVRS`) producing immutable [`AcpiBoardTopology`]
//! value objects, with polymorphic [`AcpiMemory`] / [`AcpiDiscovery`] contracts,
//! composable *Elegant Objects* decorators ([`BoundedAcpiMemory`], [`ChecksumVerifiedAcpi`],
//! [`AuditedAcpi`]), and deterministic [`FakeAcpiMemory`] test fake.

#![forbid(unsafe_code)]

use core::fmt;

use crate::iommu::IommuVendor;

/// 8-byte ACPI RSDP signature (`"RSD PTR "`).
pub const RSDP_SIGNATURE: [u8; 8] = *b"RSD PTR ";
/// RSDP v1 byte length covered by the legacy checksum.
pub const RSDP_V1_LEN: usize = 20;
/// RSDP v2 extended byte length covered by the extended checksum.
pub const RSDP_V2_LEN: usize = 36;
/// Standard ACPI System Description Table (SDT) header byte length.
pub const SDT_HEADER_LEN: usize = 36;
/// ACPI XSDT 4-byte signature.
pub const XSDT_SIGNATURE: [u8; 4] = *b"XSDT";
/// ACPI MADT 4-byte signature (`"APIC"`).
pub const MADT_SIGNATURE: [u8; 4] = *b"APIC";
/// ACPI Intel VT-d DMAR 4-byte signature.
pub const DMAR_SIGNATURE: [u8; 4] = *b"DMAR";
/// ACPI AMD-Vi IVRS 4-byte signature.
pub const IVRS_SIGNATURE: [u8; 4] = *b"IVRS";
/// ACPI High Precision Event Timer (HPET) 4-byte signature.
pub const HPET_SIGNATURE: [u8; 4] = *b"HPET";
/// ACPI PCI Express Memory-Mapped Configuration (MCFG) 4-byte signature.
pub const MCFG_SIGNATURE: [u8; 4] = *b"MCFG";
/// ACPI Fixed ACPI Description Table (FADT / `"FACP"`) 4-byte signature.
pub const FACP_SIGNATURE: [u8; 4] = *b"FACP";

/// Typed fault emitted during ACPI memory access or table discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpiFault {
    /// Physical read fell outside the permitted or mapped ACPI memory window.
    OutOfBounds { phys: u64, len: usize },
    /// RSDP signature did not match `"RSD PTR "`.
    InvalidRsdpSignature,
    /// RSDP revision was `< 2` (XSDT requires ACPI 2.0+).
    UnsupportedRevision(u8),
    /// Table 4-byte signature did not match the expected ACPI table identifier.
    InvalidSignature { expected: [u8; 4], found: [u8; 4] },
    /// ACPI 8-bit wrapping byte-sum checksum was non-zero.
    InvalidChecksum { phys: u64, len: usize },
    /// Declared ACPI table length was shorter than its mandatory header.
    TableTooShort { phys: u64, len: usize },
    /// XSDT did not contain a valid MADT (`"APIC"`) table.
    MissingMadt,
    /// Table exceeded the fixed zero-heap topology capacity.
    CapacityExceeded,
}

impl fmt::Display for AcpiFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { phys, len } => {
                write!(f, "ACPI read out of bounds at {phys:#x} ({len} bytes)")
            }
            Self::InvalidRsdpSignature => f.write_str("invalid ACPI RSDP signature"),
            Self::UnsupportedRevision(rev) => {
                write!(f, "unsupported ACPI RSDP revision {rev} (need >= 2)")
            }
            Self::InvalidSignature { expected, found } => {
                write!(
                    f,
                    "unexpected ACPI signature: expected {expected:?}, found {found:?}"
                )
            }
            Self::InvalidChecksum { phys, len } => {
                write!(f, "invalid ACPI checksum at {phys:#x} ({len} bytes)")
            }
            Self::TableTooShort { phys, len } => {
                write!(f, "ACPI table too short at {phys:#x} ({len} bytes)")
            }
            Self::MissingMadt => f.write_str("ACPI XSDT missing mandatory MADT (APIC) table"),
            Self::CapacityExceeded => f.write_str("ACPI board topology capacity exceeded"),
        }
    }
}

/// Polymorphic physical-memory reader contract for ACPI firmware tables (1 method).
pub trait AcpiMemory {
    /// Reads `dst.len()` bytes starting at physical address `phys`.
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault>;
}

impl<M: AcpiMemory + ?Sized> AcpiMemory for &M {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        (**self).read_bytes(phys, dst)
    }
}

/// Deterministic zero-heap fake [`AcpiMemory`] backed by a fixed byte window at `base_phys`.
pub struct FakeAcpiMemory<const SIZE: usize = 4096> {
    base_phys: u64,
    bytes: [u8; SIZE],
}

impl<const SIZE: usize> FakeAcpiMemory<SIZE> {
    /// Primary code-free constructor binding `base_phys` and pre-populated `bytes`.
    #[must_use]
    pub const fn with_bytes(base_phys: u64, bytes: [u8; SIZE]) -> Self {
        Self { base_phys, bytes }
    }

    /// Secondary constructor creating a zeroed memory window starting at `base_phys`.
    #[must_use]
    pub const fn new(base_phys: u64) -> Self {
        Self::with_bytes(base_phys, [0u8; SIZE])
    }

    /// Base physical address of the backing window.
    #[must_use]
    pub const fn base_phys(&self) -> u64 {
        self.base_phys
    }

    /// Byte length of the backing window.
    #[must_use]
    pub const fn size(&self) -> usize {
        SIZE
    }

    /// Writes `src` into the fake physical memory window at `phys` for test synthesis.
    pub fn write_bytes(&mut self, phys: u64, src: &[u8]) -> Result<(), AcpiFault> {
        let start = self.checked_offset(phys, src.len())?;
        self.bytes[start..start + src.len()].copy_from_slice(src);
        Ok(())
    }

    fn checked_offset(&self, phys: u64, len: usize) -> Result<usize, AcpiFault> {
        let rel = phys
            .checked_sub(self.base_phys)
            .ok_or(AcpiFault::OutOfBounds { phys, len })?;
        let start = usize::try_from(rel).map_err(|_| AcpiFault::OutOfBounds { phys, len })?;
        let end = start
            .checked_add(len)
            .ok_or(AcpiFault::OutOfBounds { phys, len })?;
        if end > SIZE {
            return Err(AcpiFault::OutOfBounds { phys, len });
        }
        Ok(start)
    }
}

impl<const SIZE: usize> AcpiMemory for FakeAcpiMemory<SIZE> {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        let start = self.checked_offset(phys, dst.len())?;
        dst.copy_from_slice(&self.bytes[start..start + dst.len()]);
        Ok(())
    }
}

/// [`AcpiMemory`] decorator confining all physical reads strictly to `[min_phys .. max_phys)`.
pub struct BoundedAcpiMemory<M> {
    origin: M,
    min_phys: u64,
    max_phys: u64,
}

impl<M> BoundedAcpiMemory<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: M, min_phys: u64, max_phys: u64) -> Self {
        Self {
            origin,
            min_phys,
            max_phys,
        }
    }

    /// Inclusive lower physical address bound.
    #[must_use]
    pub const fn min_phys(&self) -> u64 {
        self.min_phys
    }

    /// Exclusive upper physical address bound.
    #[must_use]
    pub const fn max_phys(&self) -> u64 {
        self.max_phys
    }
}

impl<M: AcpiMemory> AcpiMemory for BoundedAcpiMemory<M> {
    fn read_bytes(&self, phys: u64, dst: &mut [u8]) -> Result<(), AcpiFault> {
        let len = dst.len();
        let end = phys
            .checked_add(len as u64)
            .ok_or(AcpiFault::OutOfBounds { phys, len })?;
        if phys < self.min_phys || end > self.max_phys {
            return Err(AcpiFault::OutOfBounds { phys, len });
        }
        self.origin.read_bytes(phys, dst)
    }
}

/// Immutable ACPI 8-bit wrapping byte-sum checksum value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcpiChecksum {
    sum: u8,
}

impl AcpiChecksum {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(sum: u8) -> Self {
        Self { sum }
    }

    /// Computes the wrapping 8-bit sum over `bytes`.
    #[must_use]
    pub const fn of_bytes(bytes: &[u8]) -> Self {
        let mut acc = 0u8;
        let mut i = 0usize;
        while i < bytes.len() {
            acc = acc.wrapping_add(bytes[i]);
            i += 1;
        }
        Self::new(acc)
    }

    /// Streams `len` bytes from `memory` starting at `phys` in fixed 64-byte stack chunks.
    pub fn read_from<M: AcpiMemory + ?Sized>(
        memory: &M,
        phys: u64,
        len: usize,
    ) -> Result<Self, AcpiFault> {
        let mut acc = 0u8;
        let mut offset = 0usize;
        let mut chunk = [0u8; 64];
        while offset < len {
            let take = (len - offset).min(chunk.len());
            let addr = phys
                .checked_add(offset as u64)
                .ok_or(AcpiFault::OutOfBounds { phys, len })?;
            memory.read_bytes(addr, &mut chunk[..take])?;
            let mut i = 0usize;
            while i < take {
                acc = acc.wrapping_add(chunk[i]);
                i += 1;
            }
            offset += take;
        }
        Ok(Self::new(acc))
    }

    /// Byte value that, when added to the covered region, yields a zero ACPI checksum.
    #[must_use]
    pub const fn complement(self) -> u8 {
        0u8.wrapping_sub(self.sum)
    }

    /// Verifies that the wrapping byte-sum is zero, otherwise emits [`AcpiFault::InvalidChecksum`].
    pub const fn verify(self, phys: u64, len: usize) -> Result<(), AcpiFault> {
        if self.sum == 0 {
            Ok(())
        } else {
            Err(AcpiFault::InvalidChecksum { phys, len })
        }
    }
}

/// Encapsulated typed little-endian reader over any [`AcpiMemory`] implementation.
struct AcpiCursor<'a, M: ?Sized> {
    memory: &'a M,
}

impl<'a, M: AcpiMemory + ?Sized> AcpiCursor<'a, M> {
    const fn new(memory: &'a M) -> Self {
        Self { memory }
    }

    fn u8_at(&self, phys: u64) -> Result<u8, AcpiFault> {
        let mut buf = [0u8; 1];
        self.memory.read_bytes(phys, &mut buf)?;
        Ok(buf[0])
    }

    fn u16_at(&self, phys: u64) -> Result<u16, AcpiFault> {
        let mut buf = [0u8; 2];
        self.memory.read_bytes(phys, &mut buf)?;
        Ok(u16::from_le_bytes(buf))
    }

    fn u32_at(&self, phys: u64) -> Result<u32, AcpiFault> {
        let mut buf = [0u8; 4];
        self.memory.read_bytes(phys, &mut buf)?;
        Ok(u32::from_le_bytes(buf))
    }

    fn u64_at(&self, phys: u64) -> Result<u64, AcpiFault> {
        let mut buf = [0u8; 8];
        self.memory.read_bytes(phys, &mut buf)?;
        Ok(u64::from_le_bytes(buf))
    }

    fn sdt_header(&self, phys: u64) -> Result<AcpiSdtHeader, AcpiFault> {
        let mut raw = [0u8; SDT_HEADER_LEN];
        self.memory.read_bytes(phys, &mut raw)?;
        let signature = [raw[0], raw[1], raw[2], raw[3]];
        let length = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as usize;
        if length < SDT_HEADER_LEN {
            return Err(AcpiFault::TableTooShort { phys, len: length });
        }
        Ok(AcpiSdtHeader::new(signature, length, raw[8]))
    }
}

/// Immutable parsed 36-byte ACPI System Description Table header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcpiSdtHeader {
    signature: [u8; 4],
    length: usize,
    revision: u8,
}

impl AcpiSdtHeader {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(signature: [u8; 4], length: usize, revision: u8) -> Self {
        Self {
            signature,
            length,
            revision,
        }
    }

    /// 4-byte ASCII table signature (e.g. `*b"XSDT"`, `*b"APIC"`, `*b"DMAR"`, `*b"IVRS"`).
    #[must_use]
    pub const fn signature(self) -> [u8; 4] {
        self.signature
    }

    /// Total byte length of the table including header.
    #[must_use]
    pub const fn length(self) -> usize {
        self.length
    }

    /// Table specification revision.
    #[must_use]
    pub const fn revision(self) -> u8 {
        self.revision
    }
}

/// Immutable parsed ACPI RSDP v2 root pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RsdpV2 {
    xsdt_phys: u64,
    length: usize,
}

impl RsdpV2 {
    const fn new(xsdt_phys: u64, length: usize) -> Self {
        Self { xsdt_phys, length }
    }

    fn read_from<M: AcpiMemory + ?Sized>(memory: &M, rsdp_phys: u64) -> Result<Self, AcpiFault> {
        let mut raw = [0u8; RSDP_V2_LEN];
        memory.read_bytes(rsdp_phys, &mut raw)?;
        if raw[0..8] != RSDP_SIGNATURE {
            return Err(AcpiFault::InvalidRsdpSignature);
        }
        let revision = raw[15];
        if revision < 2 {
            return Err(AcpiFault::UnsupportedRevision(revision));
        }
        let length = u32::from_le_bytes([raw[20], raw[21], raw[22], raw[23]]) as usize;
        if length < RSDP_V2_LEN {
            return Err(AcpiFault::TableTooShort {
                phys: rsdp_phys,
                len: length,
            });
        }
        let xsdt_phys = u64::from_le_bytes([
            raw[24], raw[25], raw[26], raw[27], raw[28], raw[29], raw[30], raw[31],
        ]);
        Ok(Self::new(xsdt_phys, length))
    }
}

/// MADT Interrupt Source Override electrical polarity (no bare `bool` flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqPolarity {
    /// Conforms to the specifications of the bus (ISA = active high).
    BusDefault,
    /// Explicitly active high.
    ActiveHigh,
    /// Explicitly active low.
    ActiveLow,
}

impl IrqPolarity {
    /// Decodes ACPI MPS INTI polarity bits (`flags & 0b11`).
    #[must_use]
    pub const fn from_mps_flags(flags: u16) -> Self {
        match flags & 0b11 {
            0b01 => Self::ActiveHigh,
            0b11 => Self::ActiveLow,
            _ => Self::BusDefault,
        }
    }
}

/// MADT Interrupt Source Override trigger mode (no bare `bool` flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqTriggerMode {
    /// Conforms to the specifications of the bus (ISA = edge-triggered).
    BusDefault,
    /// Explicitly edge-triggered.
    EdgeTriggered,
    /// Explicitly level-triggered.
    LevelTriggered,
}

impl IrqTriggerMode {
    /// Decodes ACPI MPS INTI trigger-mode bits (`(flags >> 2) & 0b11`).
    #[must_use]
    pub const fn from_mps_flags(flags: u16) -> Self {
        match (flags >> 2) & 0b11 {
            0b01 => Self::EdgeTriggered,
            0b11 => Self::LevelTriggered,
            _ => Self::BusDefault,
        }
    }
}

/// Immutable ACPI MADT I/O APIC descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoApicDescriptor {
    id: u8,
    phys_base: u64,
    gsi_base: u32,
}

impl IoApicDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(id: u8, phys_base: u64, gsi_base: u32) -> Self {
        Self {
            id,
            phys_base,
            gsi_base,
        }
    }

    /// Hardware I/O APIC identifier.
    #[must_use]
    pub const fn id(self) -> u8 {
        self.id
    }

    /// Physical MMIO base address of this I/O APIC.
    #[must_use]
    pub const fn phys_base(self) -> u64 {
        self.phys_base
    }

    /// Global System Interrupt (GSI) base handled by this I/O APIC.
    #[must_use]
    pub const fn gsi_base(self) -> u32 {
        self.gsi_base
    }
}

/// Immutable ACPI MADT Interrupt Source Override mapping an ISA IRQ to a GSI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqSourceOverride {
    bus: u8,
    source_irq: u8,
    gsi: u32,
    polarity: IrqPolarity,
    trigger: IrqTriggerMode,
}

impl IrqSourceOverride {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        bus: u8,
        source_irq: u8,
        gsi: u32,
        polarity: IrqPolarity,
        trigger: IrqTriggerMode,
    ) -> Self {
        Self {
            bus,
            source_irq,
            gsi,
            polarity,
            trigger,
        }
    }

    /// Source bus identifier (`0` = ISA).
    #[must_use]
    pub const fn bus(self) -> u8 {
        self.bus
    }

    /// Bus-relative source IRQ number.
    #[must_use]
    pub const fn source_irq(self) -> u8 {
        self.source_irq
    }

    /// Target Global System Interrupt (GSI).
    #[must_use]
    pub const fn gsi(self) -> u32 {
        self.gsi
    }

    /// Electrical signal polarity.
    #[must_use]
    pub const fn polarity(self) -> IrqPolarity {
        self.polarity
    }

    /// Edge vs. level trigger mode.
    #[must_use]
    pub const fn trigger(self) -> IrqTriggerMode {
        self.trigger
    }
}

/// Immutable hardware IOMMU remapping unit discovered from ACPI `DMAR` (Intel VT-d) or
/// `IVRS` (AMD-Vi).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IommuUnit {
    vendor: IommuVendor,
    phys_base: u64,
    pci_segment: u16,
}

impl IommuUnit {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(vendor: IommuVendor, phys_base: u64, pci_segment: u16) -> Self {
        Self {
            vendor,
            phys_base,
            pci_segment,
        }
    }

    /// IOMMU silicon vendor (`IntelVtd` or `AmdVi`).
    #[must_use]
    pub const fn vendor(self) -> IommuVendor {
        self.vendor
    }

    /// Physical MMIO register base address of this IOMMU unit.
    #[must_use]
    pub const fn phys_base(self) -> u64 {
        self.phys_base
    }

    /// Associated PCI segment group number.
    #[must_use]
    pub const fn pci_segment(self) -> u16 {
        self.pci_segment
    }
}

/// Immutable High Precision Event Timer (HPET) hardware descriptor discovered from ACPI `HPET`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HpetDescriptor {
    phys_base: u64,
    comparator_count: u8,
    counter_64bit: bool,
    minimum_tick: u16,
}

impl HpetDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        phys_base: u64,
        comparator_count: u8,
        counter_64bit: bool,
        minimum_tick: u16,
    ) -> Self {
        Self {
            phys_base,
            comparator_count,
            counter_64bit,
            minimum_tick,
        }
    }

    /// Physical MMIO register base address (typically `0xFED0_0000`).
    #[must_use]
    pub const fn phys_base(self) -> u64 {
        self.phys_base
    }

    /// Number of hardware timer comparators advertised in the Event Timer Block ID.
    #[must_use]
    pub const fn comparator_count(self) -> u8 {
        self.comparator_count
    }

    /// Returns `true` if the HPET main counter is 64-bit wide (`COUNT_SIZE_CAP`).
    #[must_use]
    pub const fn is_counter_64bit(self) -> bool {
        self.counter_64bit
    }

    /// Minimum periodic clock ticks without losing interrupts.
    #[must_use]
    pub const fn minimum_tick(self) -> u16 {
        self.minimum_tick
    }
}

/// Immutable PCI Express Enhanced Configuration Access Mechanism (ECAM) segment descriptor
/// discovered from ACPI `MCFG`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct McfgSegment {
    base_phys: u64,
    segment_group: u16,
    start_bus: u8,
    end_bus: u8,
}

impl McfgSegment {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(base_phys: u64, segment_group: u16, start_bus: u8, end_bus: u8) -> Self {
        Self {
            base_phys,
            segment_group,
            start_bus,
            end_bus,
        }
    }

    /// Physical ECAM MMIO base address (typically `0xE000_0000` or `0xB000_0000`).
    #[must_use]
    pub const fn base_phys(self) -> u64 {
        self.base_phys
    }

    /// PCI segment group number (`0` on single-root PCs such as the Asus Eee PC 1015PX).
    #[must_use]
    pub const fn segment_group(self) -> u16 {
        self.segment_group
    }

    /// First PCI bus number covered by this ECAM window.
    #[must_use]
    pub const fn start_bus(self) -> u8 {
        self.start_bus
    }

    /// Last PCI bus number covered by this ECAM window (inclusive).
    #[must_use]
    pub const fn end_bus(self) -> u8 {
        self.end_bus
    }

    /// Total MMIO byte span covered by this ECAM window (`(end_bus - start_bus + 1) * 1 MiB`).
    #[must_use]
    pub const fn mmio_span(self) -> usize {
        if self.end_bus < self.start_bus {
            return 0;
        }
        ((self.end_bus - self.start_bus) as usize + 1) * (1024 * 1024)
    }
}

/// Immutable ACPI `FACP` (FADT) power-management & reset descriptor (`PM1a_CNT`, `_S5`, `RESET_REG`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FadtPowerDescriptor {
    pm1a_cnt_port: u16,
    pm1b_cnt_port: u16,
    s5_slp_typa: Option<u8>,
    s5_slp_typb: Option<u8>,
    reset_reg_io_port: Option<u16>,
    reset_value: u8,
}

impl FadtPowerDescriptor {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        pm1a_cnt_port: u16,
        pm1b_cnt_port: u16,
        s5_slp_typa: Option<u8>,
        s5_slp_typb: Option<u8>,
        reset_reg_io_port: Option<u16>,
        reset_value: u8,
    ) -> Self {
        Self {
            pm1a_cnt_port,
            pm1b_cnt_port,
            s5_slp_typa,
            s5_slp_typb,
            reset_reg_io_port,
            reset_value,
        }
    }

    /// 16-bit I/O port address of `PM1a_CNT_BLK`.
    #[must_use]
    pub const fn pm1a_cnt_port(self) -> u16 {
        self.pm1a_cnt_port
    }

    /// Optional 16-bit I/O port address of `PM1b_CNT_BLK` (`0` if absent).
    #[must_use]
    pub const fn pm1b_cnt_port(self) -> u16 {
        self.pm1b_cnt_port
    }

    /// `_S5_` sleep type value for `PM1a_CNT`, if extracted from the DSDT AML package.
    #[must_use]
    pub const fn s5_slp_typa(self) -> Option<u8> {
        self.s5_slp_typa
    }

    /// Optional `_S5_` sleep type value for `PM1b_CNT`.
    #[must_use]
    pub const fn s5_slp_typb(self) -> Option<u8> {
        self.s5_slp_typb
    }

    /// ACPI `RESET_REG` System I/O port, if advertised (`Flags.RESET_REG_SUP` & I/O space).
    #[must_use]
    pub const fn reset_reg_io_port(self) -> Option<u16> {
        self.reset_reg_io_port
    }

    /// Value to write to `RESET_REG` to trigger a clean ACPI reset.
    #[must_use]
    pub const fn reset_value(self) -> u8 {
        self.reset_value
    }
}

/// Pure `#![forbid(unsafe_code)]` AML `_S5_` package value extractor over a slice of DSDT bytes.
///
/// Locates `_S5_` followed by `PackageOp (0x12)` and decodes `(SLP_TYPa, Option<SLP_TYPb>)`.
#[must_use]
pub fn extract_s5_sleep_types(aml: &[u8]) -> Option<(u8, Option<u8>)> {
    fn decode_aml_byte(slice: &[u8]) -> Option<(u8, usize)> {
        let first = *slice.first()?;
        match first {
            0x00 => Some((0, 1)),              // ZeroOp
            0x01 => Some((1, 1)),              // OneOp
            0x0A => Some((*slice.get(1)?, 2)), // BytePrefix
            0x0B => Some((*slice.get(1)?, 3)), // WordPrefix
            0x0C => Some((*slice.get(1)?, 5)), // DWordPrefix
            _ => None,
        }
    }

    if aml.len() < 8 {
        return None;
    }
    let mut i = 0usize;
    while i + 7 < aml.len() {
        if &aml[i..i + 4] == b"_S5_" && aml[i + 4] == 0x12 {
            let pkg_lead = *aml.get(i + 5)?;
            let pkg_len_bytes = 1 + ((pkg_lead >> 6) as usize);
            let num_elements_idx = i + 5 + pkg_len_bytes;
            let num_elements = *aml.get(num_elements_idx)?;
            if num_elements >= 1 {
                let elem0_start = num_elements_idx + 1;
                if let Some((typa, used0)) = decode_aml_byte(aml.get(elem0_start..)?) {
                    let typb = if num_elements >= 2 {
                        decode_aml_byte(aml.get(elem0_start + used0..)?).map(|(v, _)| v)
                    } else {
                        None
                    };
                    return Some((typa & 0x07, typb.map(|v| v & 0x07)));
                }
            }
        }
        i += 1;
    }
    None
}

/// Immutable x86_64 board hardware topology discovered from ACPI (`MADT` + `DMAR`/`IVRS` + `HPET` + `MCFG` + `FACP`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcpiBoardTopology<
    const MAX_IOAPICS: usize = 4,
    const MAX_OVERRIDES: usize = 16,
    const MAX_IOMMUS: usize = 4,
> {
    local_apic_phys: u64,
    processor_count: u16,
    io_apics: [Option<IoApicDescriptor>; MAX_IOAPICS],
    io_apic_count: usize,
    overrides: [Option<IrqSourceOverride>; MAX_OVERRIDES],
    override_count: usize,
    iommus: [Option<IommuUnit>; MAX_IOMMUS],
    iommu_count: usize,
    hpet: Option<HpetDescriptor>,
    mcfg: Option<McfgSegment>,
    fadt: Option<FadtPowerDescriptor>,
}

impl<const MAX_IOAPICS: usize, const MAX_OVERRIDES: usize, const MAX_IOMMUS: usize>
    AcpiBoardTopology<MAX_IOAPICS, MAX_OVERRIDES, MAX_IOMMUS>
{
    /// Primary code-free constructor starting with a Local APIC base address.
    #[must_use]
    pub const fn new(local_apic_phys: u64) -> Self {
        Self {
            local_apic_phys,
            processor_count: 0,
            io_apics: [None; MAX_IOAPICS],
            io_apic_count: 0,
            overrides: [None; MAX_OVERRIDES],
            override_count: 0,
            iommus: [None; MAX_IOMMUS],
            iommu_count: 0,
            hpet: None,
            mcfg: None,
            fadt: None,
        }
    }

    /// Returns a new topology with the discovered ACPI [`HpetDescriptor`] attached.
    #[must_use]
    pub const fn with_hpet(mut self, hpet: HpetDescriptor) -> Self {
        self.hpet = Some(hpet);
        self
    }

    /// Returns the discovered HPET hardware descriptor, if ACPI published an `HPET` table.
    #[must_use]
    pub const fn hpet(&self) -> Option<HpetDescriptor> {
        self.hpet
    }

    /// Returns a new topology with the discovered PCIe ECAM [`McfgSegment`] attached.
    #[must_use]
    pub const fn with_mcfg(mut self, mcfg: McfgSegment) -> Self {
        self.mcfg = Some(mcfg);
        self
    }

    /// Returns the primary discovered PCIe ECAM [`McfgSegment`], if ACPI published an `MCFG` table.
    #[must_use]
    pub const fn mcfg(&self) -> Option<McfgSegment> {
        self.mcfg
    }

    /// Returns a new topology with the discovered ACPI [`FadtPowerDescriptor`] attached.
    #[must_use]
    pub const fn with_fadt(mut self, fadt: FadtPowerDescriptor) -> Self {
        self.fadt = Some(fadt);
        self
    }

    /// Returns the discovered ACPI FADT power/reset descriptor, if `FACP` was present.
    #[must_use]
    pub const fn fadt(&self) -> Option<FadtPowerDescriptor> {
        self.fadt
    }

    /// Returns a new topology with the 64-bit Local APIC base address updated.
    #[must_use]
    pub const fn with_local_apic_phys(mut self, local_apic_phys: u64) -> Self {
        self.local_apic_phys = local_apic_phys;
        self
    }

    /// Returns a new topology with an incremented enabled processor count.
    #[must_use]
    pub const fn with_processor(mut self) -> Self {
        self.processor_count = self.processor_count.saturating_add(1);
        self
    }

    /// Returns a new topology with `io_apic` appended.
    pub const fn with_io_apic(mut self, io_apic: IoApicDescriptor) -> Result<Self, AcpiFault> {
        if self.io_apic_count >= MAX_IOAPICS {
            return Err(AcpiFault::CapacityExceeded);
        }
        self.io_apics[self.io_apic_count] = Some(io_apic);
        self.io_apic_count += 1;
        Ok(self)
    }

    /// Returns a new topology with `irq_override` appended.
    pub const fn with_irq_override(
        mut self,
        irq_override: IrqSourceOverride,
    ) -> Result<Self, AcpiFault> {
        if self.override_count >= MAX_OVERRIDES {
            return Err(AcpiFault::CapacityExceeded);
        }
        self.overrides[self.override_count] = Some(irq_override);
        self.override_count += 1;
        Ok(self)
    }

    /// Returns a new topology with `unit` appended.
    pub const fn with_iommu(mut self, unit: IommuUnit) -> Result<Self, AcpiFault> {
        if self.iommu_count >= MAX_IOMMUS {
            return Err(AcpiFault::CapacityExceeded);
        }
        self.iommus[self.iommu_count] = Some(unit);
        self.iommu_count += 1;
        Ok(self)
    }

    /// Physical MMIO base address of the Local APIC.
    #[must_use]
    pub const fn local_apic_phys(&self) -> u64 {
        self.local_apic_phys
    }

    /// Number of enabled Local APIC processor entries discovered in MADT.
    #[must_use]
    pub const fn processor_count(&self) -> u16 {
        self.processor_count
    }

    /// Number of discovered I/O APICs.
    #[must_use]
    pub const fn io_apic_count(&self) -> usize {
        self.io_apic_count
    }

    /// Returns the I/O APIC descriptor at `index`, if present.
    #[must_use]
    pub const fn io_apic(&self, index: usize) -> Option<IoApicDescriptor> {
        if index < self.io_apic_count {
            self.io_apics[index]
        } else {
            None
        }
    }

    /// Returns the primary (first) I/O APIC descriptor, if present.
    #[must_use]
    pub const fn primary_io_apic(&self) -> Option<IoApicDescriptor> {
        self.io_apic(0)
    }

    /// Number of discovered MADT Interrupt Source Overrides.
    #[must_use]
    pub const fn irq_override_count(&self) -> usize {
        self.override_count
    }

    /// Returns the Interrupt Source Override at `index`, if present.
    #[must_use]
    pub const fn irq_override(&self, index: usize) -> Option<IrqSourceOverride> {
        if index < self.override_count {
            self.overrides[index]
        } else {
            None
        }
    }

    /// Resolves an ISA IRQ line (`0..=15`) to its Global System Interrupt (GSI),
    /// applying any matching MADT Interrupt Source Override or falling back to identity mapping.
    #[must_use]
    pub const fn resolve_isa_gsi(&self, isa_irq: u8) -> u32 {
        let mut i = 0usize;
        while i < self.override_count {
            if let Some(ov) = self.overrides[i] {
                if ov.bus() == 0 && ov.source_irq() == isa_irq {
                    return ov.gsi();
                }
            }
            i += 1;
        }
        isa_irq as u32
    }

    /// Number of discovered hardware IOMMU remapping units (`DMAR` / `IVRS`).
    #[must_use]
    pub const fn iommu_count(&self) -> usize {
        self.iommu_count
    }

    /// Returns the IOMMU unit at `index`, if present.
    #[must_use]
    pub const fn iommu_unit(&self, index: usize) -> Option<IommuUnit> {
        if index < self.iommu_count {
            self.iommus[index]
        } else {
            None
        }
    }

    /// Returns the primary (first) IOMMU unit, if present.
    #[must_use]
    pub const fn primary_iommu(&self) -> Option<IommuUnit> {
        self.iommu_unit(0)
    }

    /// Silicon vendor of the primary discovered IOMMU, or `None` on IOMMU-less boards.
    #[must_use]
    pub const fn iommu_vendor(&self) -> Option<IommuVendor> {
        match self.primary_iommu() {
            Some(unit) => Some(unit.vendor()),
            None => None,
        }
    }
}

/// Polymorphic ACPI topology discovery contract (1 method).
pub trait AcpiDiscovery {
    /// Discovers the immutable [`AcpiBoardTopology`] rooted at `rsdp_phys`.
    fn discover(&mut self, rsdp_phys: u64) -> Result<AcpiBoardTopology, AcpiFault>;
}

/// Core ACPI `RSDP v2 -> XSDT -> MADT / DMAR / IVRS` parser over any [`AcpiMemory`].
pub struct AcpiTables<M> {
    memory: M,
}

impl<M> AcpiTables<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(memory: M) -> Self {
        Self { memory }
    }

    /// Borrows the underlying [`AcpiMemory`].
    #[must_use]
    pub const fn memory(&self) -> &M {
        &self.memory
    }
}

impl<M: AcpiMemory> AcpiTables<M> {
    fn parse_madt(
        &self,
        phys: u64,
        len: usize,
        mut topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        if len < SDT_HEADER_LEN + 8 {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let lapic32 = cursor.u32_at(phys + SDT_HEADER_LEN as u64)?;
        topology = topology.with_local_apic_phys(lapic32 as u64);

        let mut offset = SDT_HEADER_LEN + 8;
        while offset + 2 <= len {
            let entry_phys = phys + offset as u64;
            let entry_type = cursor.u8_at(entry_phys)?;
            let entry_len = cursor.u8_at(entry_phys + 1)? as usize;
            if entry_len < 2 || offset + entry_len > len {
                return Err(AcpiFault::TableTooShort {
                    phys: entry_phys,
                    len: entry_len,
                });
            }
            match entry_type {
                // Type 0: Processor Local APIC (flags bit 0 = enabled, bit 1 = online capable).
                0 if entry_len >= 8 => {
                    let flags = cursor.u32_at(entry_phys + 4)?;
                    if (flags & 0b11) != 0 {
                        topology = topology.with_processor();
                    }
                }
                // Type 1: I/O APIC (id @ +2, phys_base @ +4, gsi_base @ +8).
                1 if entry_len >= 12 => {
                    let id = cursor.u8_at(entry_phys + 2)?;
                    let ioapic_phys = cursor.u32_at(entry_phys + 4)? as u64;
                    let gsi_base = cursor.u32_at(entry_phys + 8)?;
                    topology =
                        topology.with_io_apic(IoApicDescriptor::new(id, ioapic_phys, gsi_base))?;
                }
                // Type 2: Interrupt Source Override (bus @ +2, source @ +3, gsi @ +4, flags @ +8).
                2 if entry_len >= 10 => {
                    let bus = cursor.u8_at(entry_phys + 2)?;
                    let source = cursor.u8_at(entry_phys + 3)?;
                    let gsi = cursor.u32_at(entry_phys + 4)?;
                    let flags = cursor.u16_at(entry_phys + 8)?;
                    topology = topology.with_irq_override(IrqSourceOverride::new(
                        bus,
                        source,
                        gsi,
                        IrqPolarity::from_mps_flags(flags),
                        IrqTriggerMode::from_mps_flags(flags),
                    ))?;
                }
                // Type 5: 64-bit Local APIC Address Override (phys @ +4).
                5 if entry_len >= 12 => {
                    let lapic64 = cursor.u64_at(entry_phys + 4)?;
                    topology = topology.with_local_apic_phys(lapic64);
                }
                _ => {}
            }
            offset += entry_len;
        }
        Ok(topology)
    }

    fn parse_dmar(
        &self,
        phys: u64,
        len: usize,
        mut topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        const DMAR_HEADER_LEN: usize = SDT_HEADER_LEN + 12;
        if len < DMAR_HEADER_LEN {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let mut offset = DMAR_HEADER_LEN;
        while offset + 4 <= len {
            let entry_phys = phys + offset as u64;
            let struct_type = cursor.u16_at(entry_phys)?;
            let struct_len = cursor.u16_at(entry_phys + 2)? as usize;
            if struct_len < 4 || offset + struct_len > len {
                return Err(AcpiFault::TableTooShort {
                    phys: entry_phys,
                    len: struct_len,
                });
            }
            // Type 0: DRHD (DMA Remapping Hardware Unit Definition): segment @ +6, base @ +8.
            if struct_type == 0 && struct_len >= 16 {
                let segment = cursor.u16_at(entry_phys + 6)?;
                let reg_base = cursor.u64_at(entry_phys + 8)?;
                topology = topology.with_iommu(IommuUnit::new(
                    IommuVendor::IntelVtd,
                    reg_base,
                    segment,
                ))?;
            }
            offset += struct_len;
        }
        Ok(topology)
    }

    fn parse_ivrs(
        &self,
        phys: u64,
        len: usize,
        mut topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        const IVRS_HEADER_LEN: usize = SDT_HEADER_LEN + 12;
        if len < IVRS_HEADER_LEN {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let mut offset = IVRS_HEADER_LEN;
        while offset + 4 <= len {
            let entry_phys = phys + offset as u64;
            let block_type = cursor.u8_at(entry_phys)?;
            let block_len = cursor.u16_at(entry_phys + 2)? as usize;
            if block_len < 4 || offset + block_len > len {
                return Err(AcpiFault::TableTooShort {
                    phys: entry_phys,
                    len: block_len,
                });
            }
            // IVHD block types: 0x10, 0x11, 0x40 (base @ +8, pci_segment @ +16).
            if matches!(block_type, 0x10 | 0x11 | 0x40) && block_len >= 24 {
                let reg_base = cursor.u64_at(entry_phys + 8)?;
                let segment = cursor.u16_at(entry_phys + 16)?;
                topology =
                    topology.with_iommu(IommuUnit::new(IommuVendor::AmdVi, reg_base, segment))?;
            }
            offset += block_len;
        }
        Ok(topology)
    }

    fn parse_hpet(
        &self,
        phys: u64,
        len: usize,
        topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        const HPET_TABLE_MIN_LEN: usize = 56;
        if len < HPET_TABLE_MIN_LEN {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let block_id = cursor.u32_at(phys + 36)?;
        let addr_space = cursor.u8_at(phys + 40)?;
        let base_phys = cursor.u64_at(phys + 44)?;
        let minimum_tick = cursor.u16_at(phys + 53)?;
        // Only admit System Memory MMIO HPET blocks (`addr_space == 0`) with a non-zero base.
        if addr_space == 0 && base_phys != 0 {
            let comparators = (((block_id >> 8) & 0x1F) as u8).saturating_add(1);
            let counter_64bit = (block_id & (1 << 13)) != 0;
            Ok(topology.with_hpet(HpetDescriptor::new(
                base_phys,
                comparators,
                counter_64bit,
                minimum_tick,
            )))
        } else {
            Ok(topology)
        }
    }

    fn parse_mcfg(
        &self,
        phys: u64,
        len: usize,
        topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        // MCFG header = 36-byte SDT header + 8 reserved bytes = 44 bytes, followed by 16-byte entries.
        const MCFG_HEADER_LEN: usize = SDT_HEADER_LEN + 8;
        const MCFG_ENTRY_LEN: usize = 16;
        if len < MCFG_HEADER_LEN + MCFG_ENTRY_LEN {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let entry_phys = phys + MCFG_HEADER_LEN as u64;
        let base_phys = cursor.u64_at(entry_phys)?;
        let segment_group = cursor.u16_at(entry_phys + 8)?;
        let start_bus = cursor.u8_at(entry_phys + 10)?;
        let end_bus = cursor.u8_at(entry_phys + 11)?;
        if base_phys != 0 && end_bus >= start_bus {
            Ok(topology.with_mcfg(McfgSegment::new(
                base_phys,
                segment_group,
                start_bus,
                end_bus,
            )))
        } else {
            Ok(topology)
        }
    }

    fn scan_dsdt_s5(&self, dsdt_phys: u64) -> Option<(u8, Option<u8>)> {
        if dsdt_phys == 0 {
            return None;
        }
        let cursor = AcpiCursor::new(&self.memory);
        let hdr = cursor.sdt_header(dsdt_phys).ok()?;
        let total = hdr.length().min(128 * 1024);
        if total <= SDT_HEADER_LEN {
            return None;
        }
        // Scan in overlapping 64-byte sliding windows (zero-heap, overlap 16 bytes for _S5_ boundary).
        let mut buf = [0u8; 64];
        let mut offset = SDT_HEADER_LEN;
        while offset < total {
            let chunk = (total - offset).min(buf.len());
            if self
                .memory
                .read_bytes(dsdt_phys + offset as u64, &mut buf[..chunk])
                .is_err()
            {
                return None;
            }
            if let Some(found) = extract_s5_sleep_types(&buf[..chunk]) {
                return Some(found);
            }
            if offset + chunk >= total {
                break;
            }
            offset += chunk.saturating_sub(16).max(1);
        }
        None
    }

    fn parse_fadt(
        &self,
        phys: u64,
        len: usize,
        topology: AcpiBoardTopology,
    ) -> Result<AcpiBoardTopology, AcpiFault> {
        const FADT_MIN_LEN: usize = 72;
        if len < FADT_MIN_LEN {
            return Err(AcpiFault::TableTooShort { phys, len });
        }
        let cursor = AcpiCursor::new(&self.memory);
        let dsdt32 = cursor.u32_at(phys + 40)? as u64;
        let pm1a_cnt = cursor.u32_at(phys + 64)? as u16;
        let pm1b_cnt = cursor.u32_at(phys + 68)? as u16;

        let mut reset_reg_io_port = None;
        let mut reset_value = 0u8;
        if len >= 129 {
            let flags = cursor.u32_at(phys + 112)?;
            let reset_supported = (flags & (1 << 10)) != 0;
            let addr_space = cursor.u8_at(phys + 116)?;
            let reset_addr = cursor.u64_at(phys + 120)?;
            reset_value = cursor.u8_at(phys + 128)?;
            // Address Space ID 1 = System I/O port
            if reset_supported
                && addr_space == 1
                && reset_addr != 0
                && reset_addr <= u64::from(u16::MAX)
            {
                reset_reg_io_port = Some(reset_addr as u16);
            }
        }

        let dsdt_phys = if len >= 148 {
            let x_dsdt = cursor.u64_at(phys + 140)?;
            if x_dsdt != 0 {
                x_dsdt
            } else {
                dsdt32
            }
        } else {
            dsdt32
        };

        let (s5_slp_typa, s5_slp_typb) = match self.scan_dsdt_s5(dsdt_phys) {
            Some((a, b)) => (Some(a), b),
            None => (None, None),
        };

        Ok(topology.with_fadt(FadtPowerDescriptor::new(
            pm1a_cnt,
            pm1b_cnt,
            s5_slp_typa,
            s5_slp_typb,
            reset_reg_io_port,
            reset_value,
        )))
    }
}

/// Immutable validated `RSDP v2 -> XSDT` directory shared by [`AcpiTables`] and
/// [`ChecksumVerifiedAcpi`] so neither duplicates root-table parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct XsdtDirectory {
    rsdp_len: usize,
    xsdt_phys: u64,
    xsdt_len: usize,
}

impl XsdtDirectory {
    const fn new(rsdp_len: usize, xsdt_phys: u64, xsdt_len: usize) -> Self {
        Self {
            rsdp_len,
            xsdt_phys,
            xsdt_len,
        }
    }

    fn open<M: AcpiMemory + ?Sized>(memory: &M, rsdp_phys: u64) -> Result<Self, AcpiFault> {
        let rsdp = RsdpV2::read_from(memory, rsdp_phys)?;
        let xsdt = AcpiCursor::new(memory).sdt_header(rsdp.xsdt_phys)?;
        if xsdt.signature() != XSDT_SIGNATURE {
            return Err(AcpiFault::InvalidSignature {
                expected: XSDT_SIGNATURE,
                found: xsdt.signature(),
            });
        }
        Ok(Self::new(rsdp.length, rsdp.xsdt_phys, xsdt.length()))
    }

    const fn entry_count(self) -> usize {
        (self.xsdt_len - SDT_HEADER_LEN) / 8
    }

    fn table_phys<M: AcpiMemory + ?Sized>(self, memory: &M, idx: usize) -> Result<u64, AcpiFault> {
        let ptr_phys = self.xsdt_phys + (SDT_HEADER_LEN + idx * 8) as u64;
        AcpiCursor::new(memory).u64_at(ptr_phys)
    }
}

impl<M: AcpiMemory> AcpiDiscovery for AcpiTables<M> {
    fn discover(&mut self, rsdp_phys: u64) -> Result<AcpiBoardTopology, AcpiFault> {
        let dir = XsdtDirectory::open(&self.memory, rsdp_phys)?;
        let cursor = AcpiCursor::new(&self.memory);

        let mut madt_location: Option<(u64, usize)> = None;
        let mut dmar_location: Option<(u64, usize)> = None;
        let mut ivrs_location: Option<(u64, usize)> = None;
        let mut hpet_location: Option<(u64, usize)> = None;
        let mut mcfg_location: Option<(u64, usize)> = None;
        let mut fadt_location: Option<(u64, usize)> = None;

        for idx in 0..dir.entry_count() {
            let table_phys = dir.table_phys(&self.memory, idx)?;
            let hdr = cursor.sdt_header(table_phys)?;
            match hdr.signature() {
                MADT_SIGNATURE => madt_location = Some((table_phys, hdr.length())),
                DMAR_SIGNATURE => dmar_location = Some((table_phys, hdr.length())),
                IVRS_SIGNATURE => ivrs_location = Some((table_phys, hdr.length())),
                HPET_SIGNATURE => {
                    if hpet_location.is_none() {
                        hpet_location = Some((table_phys, hdr.length()));
                    }
                }
                MCFG_SIGNATURE => mcfg_location = Some((table_phys, hdr.length())),
                FACP_SIGNATURE => fadt_location = Some((table_phys, hdr.length())),
                _ => {}
            }
        }

        let (madt_phys, madt_len) = madt_location.ok_or(AcpiFault::MissingMadt)?;
        let mut topology = self.parse_madt(madt_phys, madt_len, AcpiBoardTopology::new(0))?;
        if let Some((dmar_phys, dmar_len)) = dmar_location {
            topology = self.parse_dmar(dmar_phys, dmar_len, topology)?;
        }
        if let Some((ivrs_phys, ivrs_len)) = ivrs_location {
            topology = self.parse_ivrs(ivrs_phys, ivrs_len, topology)?;
        }
        if let Some((hpet_phys, hpet_len)) = hpet_location {
            topology = self.parse_hpet(hpet_phys, hpet_len, topology)?;
        }
        if let Some((mcfg_phys, mcfg_len)) = mcfg_location {
            topology = self.parse_mcfg(mcfg_phys, mcfg_len, topology)?;
        }
        if let Some((fadt_phys, fadt_len)) = fadt_location {
            topology = self.parse_fadt(fadt_phys, fadt_len, topology)?;
        }
        Ok(topology)
    }
}

/// [`AcpiDiscovery`] decorator enforcing strict 8-bit ACPI checksum verification on
/// RSDP v1, RSDP v2, XSDT, and every XSDT-referenced SDT table before delegating discovery.
pub struct ChecksumVerifiedAcpi<D, M> {
    origin: D,
    memory: M,
}

impl<D, M> ChecksumVerifiedAcpi<D, M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: D, memory: M) -> Self {
        Self { origin, memory }
    }

    /// Borrows the wrapped [`AcpiDiscovery`].
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }
}

impl<D: AcpiDiscovery, M: AcpiMemory> AcpiDiscovery for ChecksumVerifiedAcpi<D, M> {
    fn discover(&mut self, rsdp_phys: u64) -> Result<AcpiBoardTopology, AcpiFault> {
        let dir = XsdtDirectory::open(&self.memory, rsdp_phys)?;
        AcpiChecksum::read_from(&self.memory, rsdp_phys, RSDP_V1_LEN)?
            .verify(rsdp_phys, RSDP_V1_LEN)?;
        AcpiChecksum::read_from(&self.memory, rsdp_phys, dir.rsdp_len)?
            .verify(rsdp_phys, dir.rsdp_len)?;
        AcpiChecksum::read_from(&self.memory, dir.xsdt_phys, dir.xsdt_len)?
            .verify(dir.xsdt_phys, dir.xsdt_len)?;

        let cursor = AcpiCursor::new(&self.memory);
        for idx in 0..dir.entry_count() {
            let table_phys = dir.table_phys(&self.memory, idx)?;
            let hdr = cursor.sdt_header(table_phys)?;
            AcpiChecksum::read_from(&self.memory, table_phys, hdr.length())?
                .verify(table_phys, hdr.length())?;
        }

        self.origin.discover(rsdp_phys)
    }
}

/// Immutable audit event recorded by [`AuditedAcpi`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpiAuditEvent {
    /// Discovery succeeded and produced a board topology.
    Discovered {
        rsdp_phys: u64,
        local_apic_phys: u64,
        io_apic_count: usize,
        iommu_count: usize,
    },
    /// Discovery failed with a typed [`AcpiFault`].
    Rejected { rsdp_phys: u64, fault: AcpiFault },
}

/// [`AcpiDiscovery`] decorator recording every discovery attempt into a fixed zero-heap ring log.
pub struct AuditedAcpi<D, const CAP: usize = 16> {
    origin: D,
    events: [Option<AcpiAuditEvent>; CAP],
    head: usize,
    total_attempts: u64,
}

impl<D, const CAP: usize> AuditedAcpi<D, CAP> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            events: [None; CAP],
            head: 0,
            total_attempts: 0,
        }
    }

    /// Total number of discovery attempts observed.
    #[must_use]
    pub const fn total_attempts(&self) -> u64 {
        self.total_attempts
    }

    /// Returns the recorded audit event at ring slot `index`, if populated.
    #[must_use]
    pub const fn event(&self, index: usize) -> Option<AcpiAuditEvent> {
        if index < CAP {
            self.events[index]
        } else {
            None
        }
    }

    /// Borrows the wrapped [`AcpiDiscovery`].
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.origin
    }

    fn record(&mut self, event: AcpiAuditEvent) {
        if CAP > 0 {
            self.events[self.head] = Some(event);
            self.head = (self.head + 1) % CAP;
        }
        self.total_attempts = self.total_attempts.saturating_add(1);
    }
}

impl<D: AcpiDiscovery, const CAP: usize> AcpiDiscovery for AuditedAcpi<D, CAP> {
    fn discover(&mut self, rsdp_phys: u64) -> Result<AcpiBoardTopology, AcpiFault> {
        match self.origin.discover(rsdp_phys) {
            Ok(topology) => {
                self.record(AcpiAuditEvent::Discovered {
                    rsdp_phys,
                    local_apic_phys: topology.local_apic_phys(),
                    io_apic_count: topology.io_apic_count(),
                    iommu_count: topology.iommu_count(),
                });
                Ok(topology)
            }
            Err(fault) => {
                self.record(AcpiAuditEvent::Rejected { rsdp_phys, fault });
                Err(fault)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encapsulated test fixture assembling valid checksummed ACPI tables in [`FakeAcpiMemory`].
    struct AcpiFixture<const SIZE: usize> {
        memory: FakeAcpiMemory<SIZE>,
    }

    impl<const SIZE: usize> AcpiFixture<SIZE> {
        const fn new(base_phys: u64) -> Self {
            Self {
                memory: FakeAcpiMemory::new(base_phys),
            }
        }

        fn install_rsdp(&mut self, phys: u64, xsdt_phys: u64) {
            let mut buf = [0u8; RSDP_V2_LEN];
            buf[0..8].copy_from_slice(&RSDP_SIGNATURE);
            buf[9..15].copy_from_slice(b"BADGER");
            buf[15] = 2; // ACPI 2.0+
            buf[8] = AcpiChecksum::of_bytes(&buf[..RSDP_V1_LEN]).complement();
            buf[20..24].copy_from_slice(&(RSDP_V2_LEN as u32).to_le_bytes());
            buf[24..32].copy_from_slice(&xsdt_phys.to_le_bytes());
            buf[32] = AcpiChecksum::of_bytes(&buf).complement();
            self.memory.write_bytes(phys, &buf).unwrap();
        }

        fn install_sdt(&mut self, phys: u64, signature: [u8; 4], revision: u8, payload: &[u8]) {
            let total = SDT_HEADER_LEN + payload.len();
            let mut header = [0u8; SDT_HEADER_LEN];
            header[0..4].copy_from_slice(&signature);
            header[4..8].copy_from_slice(&(total as u32).to_le_bytes());
            header[8] = revision;
            header[10..16].copy_from_slice(b"BADGER");
            let partial = AcpiChecksum::of_bytes(&header);
            let payload_sum = AcpiChecksum::of_bytes(payload);
            let combined = AcpiChecksum::new(partial.sum.wrapping_add(payload_sum.sum));
            header[9] = combined.complement();
            self.memory.write_bytes(phys, &header).unwrap();
            self.memory
                .write_bytes(phys + SDT_HEADER_LEN as u64, payload)
                .unwrap();
        }
    }

    #[test]
    fn checksum_verified_and_audited_acpi_discovers_madt_and_intel_vtd_dmar() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let dmar_phys = base + 0x400;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);

        // XSDT pointing to MADT + DMAR.
        let mut xsdt_payload = [0u8; 16];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&dmar_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);

        // MADT: LAPIC 0xFEE0_0000 + 2 CPUs + I/O APIC 0xFEC0_0000 (GSI 0) + IRQ0->GSI2 override.
        let mut madt = [0u8; 8 + 8 + 8 + 12 + 10];
        madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        madt[4..8].copy_from_slice(&1u32.to_le_bytes());
        // CPU 0 (enabled)
        madt[8] = 0;
        madt[9] = 8;
        madt[12..16].copy_from_slice(&1u32.to_le_bytes());
        // CPU 1 (enabled)
        madt[16] = 0;
        madt[17] = 8;
        madt[20..24].copy_from_slice(&1u32.to_le_bytes());
        // I/O APIC (id=1, phys=0xFEC0_0000, gsi_base=0)
        madt[24] = 1;
        madt[25] = 12;
        madt[26] = 1;
        madt[28..32].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
        madt[32..36].copy_from_slice(&0u32.to_le_bytes());
        // Interrupt Source Override: ISA IRQ 0 -> GSI 2, ActiveHigh + EdgeTriggered (flags = 0b01_01)
        madt[36] = 2;
        madt[37] = 10;
        madt[38] = 0;
        madt[39] = 0;
        madt[40..44].copy_from_slice(&2u32.to_le_bytes());
        madt[44..46].copy_from_slice(&0b0101u16.to_le_bytes());
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

        // DMAR: 12-byte header extension + 16-byte DRHD (segment=0, base=0xFED9_0000).
        let mut dmar = [0u8; 12 + 16];
        dmar[0] = 38; // 39-bit host address width
        dmar[12..14].copy_from_slice(&0u16.to_le_bytes()); // Type 0 = DRHD
        dmar[14..16].copy_from_slice(&16u16.to_le_bytes());
        dmar[18..20].copy_from_slice(&0u16.to_le_bytes()); // Segment 0
        dmar[20..28].copy_from_slice(&0xFED9_0000u64.to_le_bytes());
        fixture.install_sdt(dmar_phys, DMAR_SIGNATURE, 1, &dmar);

        let bounded = BoundedAcpiMemory::new(&fixture.memory, base, base + 2048);
        let scanner = AcpiTables::new(&bounded);
        let verified = ChecksumVerifiedAcpi::new(scanner, &bounded);
        let mut audited = AuditedAcpi::<_, 8>::new(verified);

        let topo = audited.discover(rsdp_phys).unwrap();
        assert_eq!(topo.local_apic_phys(), 0xFEE0_0000);
        assert_eq!(topo.processor_count(), 2);
        assert_eq!(topo.io_apic_count(), 1);
        assert_eq!(
            topo.primary_io_apic(),
            Some(IoApicDescriptor::new(1, 0xFEC0_0000, 0))
        );
        assert_eq!(topo.resolve_isa_gsi(0), 2);
        assert_eq!(topo.resolve_isa_gsi(4), 4);
        assert_eq!(
            topo.irq_override(0),
            Some(IrqSourceOverride::new(
                0,
                0,
                2,
                IrqPolarity::ActiveHigh,
                IrqTriggerMode::EdgeTriggered,
            ))
        );
        assert_eq!(
            topo.primary_iommu(),
            Some(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
        );
        assert_eq!(audited.total_attempts(), 1);
        assert_eq!(
            audited.event(0),
            Some(AcpiAuditEvent::Discovered {
                rsdp_phys,
                local_apic_phys: 0xFEE0_0000,
                io_apic_count: 1,
                iommu_count: 1,
            })
        );
    }

    #[test]
    fn acpi_discovers_amd_vi_ivrs_and_64bit_lapic_override() {
        let base = 0x000F_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let ivrs_phys = base + 0x400;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);

        let mut xsdt_payload = [0u8; 16];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&ivrs_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);

        // MADT with Type 5 64-bit Local APIC address override.
        let mut madt = [0u8; 8 + 12];
        madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        madt[8] = 5;
        madt[9] = 12;
        madt[12..20].copy_from_slice(&0x0000_0001_FEE0_0000u64.to_le_bytes());
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

        // IVRS: 12-byte extension + 24-byte IVHD (type=0x11, base=0xFEB0_0000, segment=1).
        let mut ivrs = [0u8; 12 + 24];
        ivrs[12] = 0x11;
        ivrs[14..16].copy_from_slice(&24u16.to_le_bytes());
        ivrs[20..28].copy_from_slice(&0xFEB0_0000u64.to_le_bytes());
        ivrs[28..30].copy_from_slice(&1u16.to_le_bytes());
        fixture.install_sdt(ivrs_phys, IVRS_SIGNATURE, 2, &ivrs);

        let mut verified =
            ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let topo = verified.discover(rsdp_phys).unwrap();
        assert_eq!(topo.local_apic_phys(), 0x0000_0001_FEE0_0000);
        assert_eq!(
            topo.primary_iommu(),
            Some(IommuUnit::new(IommuVendor::AmdVi, 0xFEB0_0000, 1))
        );
    }

    #[test]
    fn checksum_verified_acpi_rejects_corrupted_madt_and_records_audit_failure() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;

        let mut fixture = AcpiFixture::<1024>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &madt_phys.to_le_bytes());
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &[0u8; 8]);

        // Corrupt 1 byte inside MADT after checksum calculation.
        fixture.memory.write_bytes(madt_phys + 40, &[0xFF]).unwrap();

        let verified = ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let mut audited = AuditedAcpi::<_, 4>::new(verified);
        let err = audited.discover(rsdp_phys).unwrap_err();
        assert_eq!(
            err,
            AcpiFault::InvalidChecksum {
                phys: madt_phys,
                len: SDT_HEADER_LEN + 8,
            }
        );
        assert_eq!(
            audited.event(0),
            Some(AcpiAuditEvent::Rejected {
                rsdp_phys,
                fault: err
            })
        );
    }

    #[test]
    fn bounded_acpi_memory_rejects_reads_outside_firmware_window() {
        let mem = FakeAcpiMemory::<512>::new(0x000E_0000);
        let bounded = BoundedAcpiMemory::new(&mem, 0x000E_0000, 0x000E_0100);
        let mut buf = [0u8; 16];
        assert!(bounded.read_bytes(0x000E_00F0, &mut buf).is_ok());
        assert_eq!(
            bounded.read_bytes(0x000E_00F8, &mut buf),
            Err(AcpiFault::OutOfBounds {
                phys: 0x000E_00F8,
                len: 16
            })
        );
    }

    #[test]
    fn acpi_discovers_hpet_mmio_base_and_counter_width() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let hpet_phys = base + 0x300;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);
        let mut xsdt_payload = [0u8; 16];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&hpet_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &[0u8; 8]);

        // HPET payload (20 bytes after 36-byte SDT header = 56 bytes total).
        let mut hpet_payload = [0u8; 20];
        let block_id: u32 = (2 << 8) | (1 << 13); // 3 comparators, 64-bit counter
        hpet_payload[0..4].copy_from_slice(&block_id.to_le_bytes());
        hpet_payload[4] = 0; // System Memory MMIO
        hpet_payload[8..16].copy_from_slice(&0xFED0_0000u64.to_le_bytes());
        hpet_payload[17..19].copy_from_slice(&128u16.to_le_bytes());
        fixture.install_sdt(hpet_phys, HPET_SIGNATURE, 1, &hpet_payload);

        let mut acpi = ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let topology = acpi.discover(rsdp_phys).unwrap();
        let hpet = topology.hpet().expect("discovered HPET descriptor");
        assert_eq!(hpet.phys_base(), 0xFED0_0000);
        assert_eq!(hpet.comparator_count(), 3);
        assert!(hpet.is_counter_64bit());
        assert_eq!(hpet.minimum_tick(), 128);
    }

    #[test]
    fn acpi_preserves_first_hpet_when_multiple_hpet_tables_exist() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let hpet1_phys = base + 0x300;
        let hpet2_phys = base + 0x380;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);
        let mut xsdt_payload = [0u8; 24];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&hpet1_phys.to_le_bytes());
        xsdt_payload[16..24].copy_from_slice(&hpet2_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &[0u8; 8]);

        let mut hpet1 = [0u8; 20];
        hpet1[0..4].copy_from_slice(&((2u32 << 8) | (1 << 13)).to_le_bytes());
        hpet1[8..16].copy_from_slice(&0xFED0_0000u64.to_le_bytes());
        fixture.install_sdt(hpet1_phys, HPET_SIGNATURE, 1, &hpet1);

        let mut hpet2 = [0u8; 20];
        hpet2[0..4].copy_from_slice(&((1u32 << 8) | (1 << 13)).to_le_bytes());
        hpet2[8..16].copy_from_slice(&0xFED0_1000u64.to_le_bytes());
        fixture.install_sdt(hpet2_phys, HPET_SIGNATURE, 1, &hpet2);

        let mut acpi = ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let topology = acpi.discover(rsdp_phys).unwrap();
        let hpet = topology.hpet().expect("discovered primary HPET");
        assert_eq!(hpet.phys_base(), 0xFED0_0000);
        assert_eq!(hpet.comparator_count(), 3);
    }

    #[test]
    fn acpi_discovers_mcfg_pcie_ecam_segment() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let mcfg_phys = base + 0x300;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);
        let mut xsdt_payload = [0u8; 16];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&mcfg_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &[0u8; 8]);

        // MCFG payload = 8 reserved bytes + 16-byte allocation entry (total 60 bytes with header).
        let mut mcfg_payload = [0u8; 24];
        mcfg_payload[8..16].copy_from_slice(&0xE000_0000u64.to_le_bytes());
        mcfg_payload[16..18].copy_from_slice(&0u16.to_le_bytes());
        mcfg_payload[18] = 0; // start_bus
        mcfg_payload[19] = 63; // end_bus
        fixture.install_sdt(mcfg_phys, MCFG_SIGNATURE, 1, &mcfg_payload);

        let mut acpi = ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let topology = acpi.discover(rsdp_phys).unwrap();
        let mcfg = topology.mcfg().expect("discovered MCFG segment");
        assert_eq!(mcfg.base_phys(), 0xE000_0000);
        assert_eq!(mcfg.segment_group(), 0);
        assert_eq!(mcfg.start_bus(), 0);
        assert_eq!(mcfg.end_bus(), 63);
        assert_eq!(mcfg.mmio_span(), 64 * 1024 * 1024);
    }

    #[test]
    fn acpi_discovers_facp_pm1a_cnt_reset_reg_and_dsdt_s5_sleep_types() {
        let base = 0x000E_0000u64;
        let rsdp_phys = base;
        let xsdt_phys = base + 0x100;
        let madt_phys = base + 0x200;
        let facp_phys = base + 0x300;
        let dsdt_phys = base + 0x500;

        let mut fixture = AcpiFixture::<2048>::new(base);
        fixture.install_rsdp(rsdp_phys, xsdt_phys);
        let mut xsdt_payload = [0u8; 16];
        xsdt_payload[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_payload[8..16].copy_from_slice(&facp_phys.to_le_bytes());
        fixture.install_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_payload);
        fixture.install_sdt(madt_phys, MADT_SIGNATURE, 4, &[0u8; 8]);

        // DSDT containing AML Name(_S5_, Package(4) { 0x05, 0x05, 0, 0 })
        let dsdt_aml: [u8; 16] = [
            0x08, b'_', b'S', b'5', b'_', 0x12, 0x0A, 0x04, 0x0A, 0x05, 0x0A, 0x05, 0x00, 0x00,
            0x00, 0x00,
        ];
        fixture.install_sdt(dsdt_phys, *b"DSDT", 2, &dsdt_aml);

        // FADT payload: 148 - 36 = 112 bytes after 36-byte SDT header.
        let mut fadt_payload = [0u8; 112];
        // DSDT @ table+40 -> payload+4
        fadt_payload[4..8].copy_from_slice(&(dsdt_phys as u32).to_le_bytes());
        // PM1a_CNT_BLK @ table+64 -> payload+28 (0x0804 typical ICH7-M)
        fadt_payload[28..32].copy_from_slice(&0x0804u32.to_le_bytes());
        // Flags @ table+112 -> payload+76: RESET_REG_SUP (bit 10)
        fadt_payload[76..80].copy_from_slice(&(1u32 << 10).to_le_bytes());
        // RESET_REG GAS @ table+116 -> payload+80: space=1 (System I/O), addr=0x0CF9
        fadt_payload[80] = 1;
        fadt_payload[84..92].copy_from_slice(&0x0CF9u64.to_le_bytes());
        // RESET_VALUE @ table+128 -> payload+92
        fadt_payload[92] = 0x06;
        // X_DSDT @ table+140 -> payload+104
        fadt_payload[104..112].copy_from_slice(&dsdt_phys.to_le_bytes());
        fixture.install_sdt(facp_phys, FACP_SIGNATURE, 4, &fadt_payload);

        let mut acpi = ChecksumVerifiedAcpi::new(AcpiTables::new(&fixture.memory), &fixture.memory);
        let topology = acpi.discover(rsdp_phys).unwrap();
        let fadt = topology.fadt().expect("discovered FADT power descriptor");
        assert_eq!(fadt.pm1a_cnt_port(), 0x0804);
        assert_eq!(fadt.pm1b_cnt_port(), 0);
        assert_eq!(fadt.s5_slp_typa(), Some(5));
        assert_eq!(fadt.s5_slp_typb(), Some(5));
        assert_eq!(fadt.reset_reg_io_port(), Some(0x0CF9));
        assert_eq!(fadt.reset_value(), 0x06);
    }
}
