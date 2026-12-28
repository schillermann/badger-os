//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap PCIe Enhanced Configuration Access
//! Mechanism (ECAM) scanner driven by ACPI `MCFG` ([`McfgSegment`]).
//!
//! Discovers PCIe functions (such as the Asus Eee PC 1015PX's Intel ICH7-M AHCI SATA controller
//! at `00:1f.2`, `Class 0x01`, `Subclass 0x06`, `ProgIF 0x01`, `8086:27c1`) and reads `BAR5`
//! (`ABAR`) through the hardware-blind [`MmioBus`] contract.

#![forbid(unsafe_code)]

use crate::acpi::McfgSegment;
use crate::io::{BusFault, MmioBus};

/// PCI Mass Storage Controller class code (`0x01`).
pub const PCI_CLASS_MASS_STORAGE: u8 = 0x01;
/// PCI Serial ATA (SATA) subclass code (`0x06`).
pub const PCI_SUBCLASS_SATA: u8 = 0x06;
/// PCI AHCI 1.0+ programming interface (`0x01`).
pub const PCI_PROGIF_AHCI: u8 = 0x01;

/// PCI Serial Bus Controller class code (`0x0C`).
pub const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
/// PCI USB Controller subclass code (`0x03`).
pub const PCI_SUBCLASS_USB: u8 = 0x03;
/// PCI USB 3.0+ eXtensible Host Controller Interface (xHCI) programming interface (`0x30`).
pub const PCI_PROGIF_XHCI: u8 = 0x30;

/// PCI Multimedia Controller class code (`0x04`).
pub const PCI_CLASS_MULTIMEDIA: u8 = 0x04;
/// PCI High Definition Audio (Intel HDA) subclass code (`0x03`).
pub const PCI_SUBCLASS_HDA: u8 = 0x03;

/// Intel PCI Vendor ID (`0x8086`).
pub const PCI_VENDOR_INTEL: u16 = 0x8086;
/// Intel 82801GBM/GHM (ICH7-M) SATA AHCI Device ID (`0x27C1`, Asus Eee PC 1015PX).
pub const PCI_DEVICE_ICH7M_AHCI: u16 = 0x27C1;
/// Intel Lynx Point-LP Serial IO LPSS I²C Controller #0 Device ID (`0x9C61`, Haswell-ULT).
pub const PCI_DEVICE_LPT_LP_I2C0: u16 = 0x9C61;
/// Intel Lynx Point-LP Serial IO LPSS I²C Controller #1 Device ID (`0x9C62`, Haswell-ULT).
pub const PCI_DEVICE_LPT_LP_I2C1: u16 = 0x9C62;

/// PCI config register offset: Vendor ID (low 16) + Device ID (high 16).
pub const PCI_REG_VENDOR_DEVICE: u16 = 0x00;
/// PCI config register offset: Command (low 16) + Status (high 16).
pub const PCI_REG_COMMAND_STATUS: u16 = 0x04;
/// PCI config register offset: Revision + ProgIF + Subclass + Class Code.
pub const PCI_REG_CLASS_REVISION: u16 = 0x08;
/// PCI config register offset: Cache Line / Latency / Header Type / BIST.
pub const PCI_REG_HEADER_TYPE: u16 = 0x0C;
/// PCI config register offset: BAR0 (low 32 bits of MMIO base, e.g. xHCI registers).
pub const PCI_REG_BAR0: u16 = 0x10;
/// PCI config register offset: BAR1 (upper 32 bits when BAR0 is a 64-bit MMIO BAR).
pub const PCI_REG_BAR1: u16 = 0x14;
/// PCI config register offset: BAR5 (`ABAR` — AHCI Base Memory Register).
pub const PCI_REG_BAR5: u16 = 0x24;
/// PCI config register offset: Capabilities Pointer (low 8 bits, 4-byte aligned when valid).
pub const PCI_REG_CAP_PTR: u16 = 0x34;
/// Intel HDA Traffic Class Select (`TCSEL`, low 3 bits select traffic class; `0` = TC0 snooped).
pub const PCI_REG_INTEL_HDA_TCSEL: u16 = 0x44;
/// Intel 8 Series / Lynx Point-LP HDA Clock Gating Control (`CGCTL`, `0x48`).
pub const PCI_REG_INTEL_HDA_CGCTL: u16 = 0x48;
/// PCI Power Management Control/Status Register (`PMCSR`) on Intel LPSS functions (`0x84`).
pub const PCI_REG_PMCSR: u16 = 0x84;

/// PCI Capability ID for PCI Power Management (`0x01`).
pub const PCI_CAP_ID_PM: u8 = 0x01;

/// PCI Command bit 1: Memory Space Enable (required to access MMIO BARs such as `ABAR`).
pub const PCI_CMD_MEMORY_SPACE: u32 = 1 << 1;
/// PCI Command bit 2: Bus Master Enable (required for AHCI DMA).
pub const PCI_CMD_BUS_MASTER: u32 = 1 << 2;
/// PCI Command bit 10: Interrupt Disable (`0` = INTx enabled).
pub const PCI_CMD_INTX_DISABLE: u32 = 1 << 10;
/// PCI Status bit 4 (bit 20 of `PCI_REG_COMMAND_STATUS`): Capabilities List present.
pub const PCI_STATUS_CAP_LIST: u32 = 1 << 20;

/// Immutable PCIe Bus / Device / Function address (`bus: 0..=255`, `device: 0..32`, `function: 0..8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciBdf {
    bus: u8,
    device: u8,
    function: u8,
}

impl PciBdf {
    /// Validated primary constructor (`device < 32`, `function < 8`).
    #[must_use]
    pub const fn new(bus: u8, device: u8, function: u8) -> Option<Self> {
        if device >= 32 || function >= 8 {
            return None;
        }
        Some(Self {
            bus,
            device,
            function,
        })
    }

    /// PCI bus number (`0..=255`).
    #[must_use]
    pub const fn bus(self) -> u8 {
        self.bus
    }

    /// PCI device slot (`0..32`).
    #[must_use]
    pub const fn device(self) -> u8 {
        self.device
    }

    /// PCI function number (`0..8`).
    #[must_use]
    pub const fn function(self) -> u8 {
        self.function
    }

    /// Computes the byte offset of 4-byte-aligned register `reg` (`0..4096`) relative to
    /// `segment.base_phys()`, returning `None` if `self.bus` is outside `[start_bus..=end_bus]`
    /// or `reg` is unaligned / out of 4 KiB ECAM space.
    #[must_use]
    pub const fn ecam_offset(self, segment: McfgSegment, reg: u16) -> Option<usize> {
        if self.bus < segment.start_bus() || self.bus > segment.end_bus() {
            return None;
        }
        if reg >= 4096 || (reg & 0x3) != 0 {
            return None;
        }
        let rel_bus = (self.bus - segment.start_bus()) as usize;
        let offset = (rel_bus << 20)
            | ((self.device as usize) << 15)
            | ((self.function as usize) << 12)
            | (reg as usize);
        Some(offset)
    }
}

/// Immutable PCI Vendor / Device identity pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciIdentity {
    vendor_id: u16,
    device_id: u16,
}

impl PciIdentity {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(vendor_id: u16, device_id: u16) -> Self {
        Self {
            vendor_id,
            device_id,
        }
    }
}

/// Immutable PCI Class / Subclass / ProgIF / Revision quadruple.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciClass {
    class_code: u8,
    subclass: u8,
    prog_if: u8,
    revision: u8,
}

impl PciClass {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(class_code: u8, subclass: u8, prog_if: u8, revision: u8) -> Self {
        Self {
            class_code,
            subclass,
            prog_if,
            revision,
        }
    }
}

/// Immutable decoded physical MMIO base addresses for `BAR0` (e.g. xHCI) and `BAR5` (e.g. AHCI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciBars {
    bar0_phys: u64,
    bar5_phys: u64,
}

impl PciBars {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(bar0_phys: u64, bar5_phys: u64) -> Self {
        Self {
            bar0_phys,
            bar5_phys,
        }
    }
}

/// Immutable discovered PCIe function descriptor including its decoded MMIO BAR bases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciDeviceDescriptor {
    bdf: PciBdf,
    identity: PciIdentity,
    class: PciClass,
    bars: PciBars,
}

impl PciDeviceDescriptor {
    /// Primary code-free constructor (4 cohesive value objects).
    #[must_use]
    pub const fn new(bdf: PciBdf, identity: PciIdentity, class: PciClass, bars: PciBars) -> Self {
        Self {
            bdf,
            identity,
            class,
            bars,
        }
    }

    /// Bus/Device/Function location.
    #[must_use]
    pub const fn bdf(self) -> PciBdf {
        self.bdf
    }

    /// 16-bit PCI Vendor ID (e.g. `0x8086` for Intel).
    #[must_use]
    pub const fn vendor_id(self) -> u16 {
        self.identity.vendor_id
    }

    /// 16-bit PCI Device ID (e.g. `0x27C1` for ICH7-M AHCI).
    #[must_use]
    pub const fn device_id(self) -> u16 {
        self.identity.device_id
    }

    /// PCI Base Class Code (`0x01` = Mass Storage, `0x0C` = Serial Bus).
    #[must_use]
    pub const fn class_code(self) -> u8 {
        self.class.class_code
    }

    /// PCI Subclass Code (`0x06` = SATA, `0x03` = USB).
    #[must_use]
    pub const fn subclass(self) -> u8 {
        self.class.subclass
    }

    /// PCI Programming Interface (`0x01` = AHCI 1.0+, `0x30` = xHCI).
    #[must_use]
    pub const fn prog_if(self) -> u8 {
        self.class.prog_if
    }

    /// Silicon Revision ID.
    #[must_use]
    pub const fn revision(self) -> u8 {
        self.class.revision
    }

    /// Decoded physical MMIO base address from `BAR0` (32-bit or 64-bit, e.g. xHCI registers).
    #[must_use]
    pub const fn bar0_phys(self) -> u64 {
        self.bars.bar0_phys
    }

    /// Decoded physical MMIO base address from `BAR5` (`ABAR` for AHCI controllers).
    #[must_use]
    pub const fn bar5_phys(self) -> u64 {
        self.bars.bar5_phys
    }

    /// Returns `true` if this PCIe function is a standard AHCI 1.0+ SATA HBA (`01:06:01`).
    #[must_use]
    pub const fn is_ahci(self) -> bool {
        self.class.class_code == PCI_CLASS_MASS_STORAGE
            && self.class.subclass == PCI_SUBCLASS_SATA
            && self.class.prog_if == PCI_PROGIF_AHCI
    }

    /// Returns `true` if this PCIe function is a standard USB xHCI controller (`0C:03:30`).
    #[must_use]
    pub const fn is_xhci(self) -> bool {
        self.class.class_code == PCI_CLASS_SERIAL_BUS
            && self.class.subclass == PCI_SUBCLASS_USB
            && self.class.prog_if == PCI_PROGIF_XHCI
    }

    /// Returns `true` if this PCIe function is an Intel High Definition Audio controller (`04:03`).
    #[must_use]
    pub const fn is_hda(self) -> bool {
        self.class.class_code == PCI_CLASS_MULTIMEDIA && self.class.subclass == PCI_SUBCLASS_HDA
    }

    /// Returns `true` if this PCIe function is an Intel Lynx Point-LP Serial IO LPSS I²C
    /// controller (`8086:9c61` = I2C0, `8086:9c62` = I2C1).
    #[must_use]
    pub const fn is_intel_lpss_i2c(self) -> bool {
        self.identity.vendor_id == PCI_VENDOR_INTEL
            && matches!(
                self.identity.device_id,
                PCI_DEVICE_LPT_LP_I2C0 | PCI_DEVICE_LPT_LP_I2C1
            )
    }

    /// Returns the zero-based Intel LPSS I²C bus index (`0` for `9c61`, `1` for `9c62`).
    #[must_use]
    pub const fn intel_lpss_i2c_bus_index(self) -> Option<u8> {
        if self.identity.vendor_id != PCI_VENDOR_INTEL {
            return None;
        }
        match self.identity.device_id {
            PCI_DEVICE_LPT_LP_I2C0 => Some(0),
            PCI_DEVICE_LPT_LP_I2C1 => Some(1),
            _ => None,
        }
    }

    /// Returns `true` if this function matches the Asus Eee PC 1015PX Intel ICH7-M AHCI (`8086:27c1`).
    #[must_use]
    pub const fn is_ich7m_ahci(self) -> bool {
        self.is_ahci()
            && self.identity.vendor_id == PCI_VENDOR_INTEL
            && self.identity.device_id == PCI_DEVICE_ICH7M_AHCI
    }
}

/// Polymorphic PCIe ECAM configuration-space contract (2 methods, dyn-compatible).
pub trait PciConfigSpace {
    /// Reads a 32-bit PCI configuration register at `(bdf, reg)`.
    fn read_u32(&self, bdf: PciBdf, reg: u16) -> Result<u32, BusFault>;

    /// Writes a 32-bit PCI configuration register at `(bdf, reg)`.
    fn write_u32(&mut self, bdf: PciBdf, reg: u16, value: u32) -> Result<(), BusFault>;
}

impl<C: PciConfigSpace + ?Sized> PciConfigSpace for &mut C {
    fn read_u32(&self, bdf: PciBdf, reg: u16) -> Result<u32, BusFault> {
        (**self).read_u32(bdf, reg)
    }

    fn write_u32(&mut self, bdf: PciBdf, reg: u16, value: u32) -> Result<(), BusFault> {
        (**self).write_u32(bdf, reg, value)
    }
}

/// Concrete [`PciConfigSpace`] backed by any [`MmioBus`] mapped at [`McfgSegment::base_phys`].
pub struct EcamConfigSpace<M> {
    segment: McfgSegment,
    mmio: M,
}

impl<M> EcamConfigSpace<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(segment: McfgSegment, mmio: M) -> Self {
        Self { segment, mmio }
    }

    /// Returns the ACPI [`McfgSegment`] backing this ECAM space.
    #[must_use]
    pub const fn segment(&self) -> McfgSegment {
        self.segment
    }
}

impl<M: MmioBus> PciConfigSpace for EcamConfigSpace<M> {
    fn read_u32(&self, bdf: PciBdf, reg: u16) -> Result<u32, BusFault> {
        let offset = bdf
            .ecam_offset(self.segment, reg)
            .ok_or(BusFault::OutOfRange)?;
        self.mmio.read_u32(offset)
    }

    fn write_u32(&mut self, bdf: PciBdf, reg: u16, value: u32) -> Result<(), BusFault> {
        let offset = bdf
            .ecam_offset(self.segment, reg)
            .ok_or(BusFault::OutOfRange)?;
        self.mmio.write_u32(offset, value)
    }
}

/// Deterministic zero-heap fake [`PciConfigSpace`] for host unit & integration tests.
pub struct FakePciConfigSpace<const MAX_DEVICES: usize = 8> {
    slots: [Option<FakePciEntry>; MAX_DEVICES],
    count: usize,
}

#[derive(Clone, Copy)]
struct FakePciEntry {
    bdf: PciBdf,
    regs: [u32; 36],
}

impl<const MAX_DEVICES: usize> FakePciConfigSpace<MAX_DEVICES> {
    /// Primary code-free constructor creating an empty PCI bus (unpopulated slots read `0xFFFF_FFFF`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_DEVICES],
            count: 0,
        }
    }

    /// Registers a synthetic PCI function with its `vendor_id`, `device_id`, class triple,
    /// `multi_function` header flag, and `BAR5` MMIO address.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_device(
        &mut self,
        bdf: PciBdf,
        vendor_id: u16,
        device_id: u16,
        class_code: u8,
        subclass: u8,
        prog_if: u8,
        revision: u8,
        multi_function: bool,
        bar5_phys: u32,
    ) -> bool {
        if self.count >= MAX_DEVICES {
            return false;
        }
        let mut regs = [0u32; 36];
        regs[0] = u32::from(vendor_id) | (u32::from(device_id) << 16);
        regs[2] = u32::from(revision)
            | (u32::from(prog_if) << 8)
            | (u32::from(subclass) << 16)
            | (u32::from(class_code) << 24);
        regs[3] = if multi_function { 0x0080_0000 } else { 0 };
        regs[9] = bar5_phys & !0xF;
        self.slots[self.count] = Some(FakePciEntry { bdf, regs });
        self.count += 1;
        true
    }

    /// Registers a synthetic PCI function with a 64-bit `BAR0`/`BAR1` MMIO base (e.g. xHCI).
    pub fn insert_bar0_device(
        &mut self,
        bdf: PciBdf,
        identity: PciIdentity,
        class: PciClass,
        bar0_phys: u64,
    ) -> bool {
        if self.count >= MAX_DEVICES {
            return false;
        }
        let mut regs = [0u32; 36];
        regs[0] = u32::from(identity.vendor_id) | (u32::from(identity.device_id) << 16);
        regs[2] = u32::from(class.revision)
            | (u32::from(class.prog_if) << 8)
            | (u32::from(class.subclass) << 16)
            | (u32::from(class.class_code) << 24);
        // BAR0 @ reg 0x10 (idx 4): mark 64-bit MMIO type (`0b10 << 1 = 0x4`).
        regs[4] = ((bar0_phys as u32) & !0xF) | 0x4;
        regs[5] = (bar0_phys >> 32) as u32;
        self.slots[self.count] = Some(FakePciEntry { bdf, regs });
        self.count += 1;
        true
    }
}

impl<const MAX_DEVICES: usize> Default for FakePciConfigSpace<MAX_DEVICES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_DEVICES: usize> PciConfigSpace for FakePciConfigSpace<MAX_DEVICES> {
    fn read_u32(&self, bdf: PciBdf, reg: u16) -> Result<u32, BusFault> {
        if (reg & 0x3) != 0 || reg >= 4096 {
            return Err(BusFault::Unaligned);
        }
        let idx = (reg / 4) as usize;
        for entry in self.slots[..self.count].iter().flatten() {
            if entry.bdf == bdf {
                return Ok(entry.regs.get(idx).copied().unwrap_or(0));
            }
        }
        Ok(0xFFFF_FFFF)
    }

    fn write_u32(&mut self, bdf: PciBdf, reg: u16, value: u32) -> Result<(), BusFault> {
        if (reg & 0x3) != 0 || reg >= 4096 {
            return Err(BusFault::Unaligned);
        }
        let idx = (reg / 4) as usize;
        for entry in self.slots[..self.count].iter_mut().flatten() {
            if entry.bdf == bdf {
                if let Some(slot) = entry.regs.get_mut(idx) {
                    *slot = value;
                }
                return Ok(());
            }
        }
        Ok(())
    }
}

/// Bounded PCIe ECAM bus scanner discovering AHCI controllers and enabling MMIO/Bus-Master access.
pub struct PciEcamScanner<C> {
    config: C,
    start_bus: u8,
    end_bus: u8,
}

impl<C> PciEcamScanner<C> {
    /// Primary code-free constructor scanning `[start_bus..=end_bus]`.
    #[must_use]
    pub const fn new(config: C, start_bus: u8, end_bus: u8) -> Self {
        Self {
            config,
            start_bus,
            end_bus,
        }
    }

    /// Borrows the underlying [`PciConfigSpace`].
    #[must_use]
    pub const fn config(&self) -> &C {
        &self.config
    }

    /// Mutably borrows the underlying [`PciConfigSpace`].
    pub fn config_mut(&mut self) -> &mut C {
        &mut self.config
    }
}

impl<C: PciConfigSpace> PciEcamScanner<C> {
    /// Probes a single `(bus, device, function)` returning `None` if unpopulated (`vendor == 0xFFFF`).
    pub fn probe_function(&self, bdf: PciBdf) -> Result<Option<PciDeviceDescriptor>, BusFault> {
        let id_reg = self.config.read_u32(bdf, PCI_REG_VENDOR_DEVICE)?;
        let vendor_id = (id_reg & 0xFFFF) as u16;
        if vendor_id == 0xFFFF || vendor_id == 0x0000 {
            return Ok(None);
        }
        let device_id = ((id_reg >> 16) & 0xFFFF) as u16;
        let class_reg = self.config.read_u32(bdf, PCI_REG_CLASS_REVISION)?;
        let revision = (class_reg & 0xFF) as u8;
        let prog_if = ((class_reg >> 8) & 0xFF) as u8;
        let subclass = ((class_reg >> 16) & 0xFF) as u8;
        let class_code = ((class_reg >> 24) & 0xFF) as u8;
        let bar0_phys = self.read_mmio_bar0(bdf)?;
        let raw_bar5 = self.config.read_u32(bdf, PCI_REG_BAR5)?;
        let bar5_phys = if (raw_bar5 & 1) == 0 {
            u64::from(raw_bar5 & !0xF)
        } else {
            0
        };
        Ok(Some(PciDeviceDescriptor::new(
            bdf,
            PciIdentity::new(vendor_id, device_id),
            PciClass::new(class_code, subclass, prog_if, revision),
            PciBars::new(bar0_phys, bar5_phys),
        )))
    }

    fn read_mmio_bar0(&self, bdf: PciBdf) -> Result<u64, BusFault> {
        let raw_low = self.config.read_u32(bdf, PCI_REG_BAR0)?;
        if (raw_low & 1) != 0 {
            return Ok(0);
        }
        let low = u64::from(raw_low & !0xF);
        let bar_type = (raw_low >> 1) & 0x3;
        if bar_type == 0x2 {
            let high = u64::from(self.config.read_u32(bdf, PCI_REG_BAR1)?);
            Ok(low | (high << 32))
        } else {
            Ok(low)
        }
    }

    /// Scans `[start_bus..=end_bus]` and returns the first AHCI 1.0+ SATA controller (`01:06:01`)
    /// with a valid non-zero `BAR5` (`ABAR`), handling multi-function PCI devices (like `00:1f.x`).
    pub fn find_ahci_controller(&self) -> Result<Option<PciDeviceDescriptor>, BusFault> {
        self.find_matching(|desc| desc.is_ahci() && desc.bar5_phys() != 0)
    }

    /// Scans `[start_bus..=end_bus]` and returns the first USB xHCI controller (`0C:03:30`)
    /// with a valid non-zero `BAR0` MMIO base (e.g. Intel 8 Series `8086:9c31` at `00:14.0`).
    pub fn find_xhci_controller(&self) -> Result<Option<PciDeviceDescriptor>, BusFault> {
        self.find_matching(|desc| desc.is_xhci() && desc.bar0_phys() != 0)
    }

    /// Scans `[start_bus..=end_bus]` and returns the first Intel High Definition Audio controller
    /// (`04:03`) with a valid non-zero `BAR0` MMIO base (e.g. ICH7-M `8086:27d8`, Lynx Point-LP
    /// `8086:9c20`, or QEMU `ich9-intel-hda` / `intel-hda`).
    pub fn find_hda_controller(&self) -> Result<Option<PciDeviceDescriptor>, BusFault> {
        self.find_matching(|desc| desc.is_hda() && desc.bar0_phys() != 0)
    }

    /// Scans `[start_bus..=end_bus]` and returns up to `4` Intel High Definition Audio controllers
    /// (`04:03`) with valid non-zero `BAR0` MMIO bases (e.g. Haswell-ULT HDMI `00:03.0` +
    /// Lynx Point-LP PCH analog `00:1b.0` on Surface Pro 3).
    pub fn find_hda_controllers(
        &self,
    ) -> Result<([Option<PciDeviceDescriptor>; 4], usize), BusFault> {
        self.collect_matching(|desc| desc.is_hda() && desc.bar0_phys() != 0)
    }

    /// Scans `[start_bus..=end_bus]` and returns up to `2` PCI-mode Intel Lynx Point-LP LPSS I²C
    /// controllers (`8086:9c61` / `8086:9c62`) with valid non-zero `BAR0` MMIO bases.
    pub fn find_lpss_i2c_controllers(
        &self,
    ) -> Result<([Option<PciDeviceDescriptor>; 2], usize), BusFault> {
        self.collect_matching(|desc| desc.is_intel_lpss_i2c() && desc.bar0_phys() != 0)
    }

    /// Transitions a PCI-mode Intel LPSS function out of `D3hot` into `D0` by clearing bits `[1:0]`
    /// of `PMCSR` (`0x84`) if currently non-zero.
    pub fn wake_d0(&mut self, bdf: PciBdf) -> Result<(), BusFault> {
        let pmcsr = self.config.read_u32(bdf, PCI_REG_PMCSR)?;
        if (pmcsr & 0x3) != 0 && pmcsr != 0xFFFF_FFFF {
            self.config.write_u32(bdf, PCI_REG_PMCSR, pmcsr & !0x3)?;
        }
        Ok(())
    }

    /// Walks the standard PCI Capabilities List (`0x34`) to locate the PCI Power Management
    /// capability (`0x01`, e.g. offset `0x50` on Intel 8 Series HDA `00:1b.0`) and clears
    /// `PMCSR[1:0]` from `D1`/`D2`/`D3hot` into `D0`. Returns `Ok(true)` when a state transition
    /// was written so the caller can enforce the PCIe 10 ms D3→D0 recovery delay.
    pub fn wake_pm_cap_d0(&mut self, bdf: PciBdf) -> Result<bool, BusFault> {
        let cmd_sts = self.config.read_u32(bdf, PCI_REG_COMMAND_STATUS)?;
        if (cmd_sts & PCI_STATUS_CAP_LIST) == 0 {
            return Ok(false);
        }
        let mut ptr = (self.config.read_u32(bdf, PCI_REG_CAP_PTR)? & 0xFC) as u16;
        for _ in 0..48 {
            if !(0x40..0xFC).contains(&ptr) {
                break;
            }
            let cap_hdr = self.config.read_u32(bdf, ptr)?;
            if cap_hdr == 0xFFFF_FFFF {
                break;
            }
            let cap_id = (cap_hdr & 0xFF) as u8;
            if cap_id == PCI_CAP_ID_PM {
                let pmcsr_reg = ptr + 4;
                let pmcsr = self.config.read_u32(bdf, pmcsr_reg)?;
                if (pmcsr & 0x3) != 0 && pmcsr != 0xFFFF_FFFF {
                    self.config.write_u32(bdf, pmcsr_reg, pmcsr & !0x3)?;
                    return Ok(true);
                }
                return Ok(false);
            }
            let next = ((cap_hdr >> 8) & 0xFC) as u16;
            if next == ptr {
                break;
            }
            ptr = next;
        }
        Ok(false)
    }

    /// Clears Intel HDA `TCSEL[2:0]` (`0x44`) to `TC0` so bus-master audio DMA always snoops CPU
    /// Write-Back caches (prevents silent stale-RAM reads when firmware selects a non-snooped TC).
    pub fn clear_intel_hda_tcsel(&mut self, bdf: PciBdf) -> Result<(), BusFault> {
        let reg = self.config.read_u32(bdf, PCI_REG_INTEL_HDA_TCSEL)?;
        if (reg & 0x07) != 0 && reg != 0xFFFF_FFFF {
            self.config
                .write_u32(bdf, PCI_REG_INTEL_HDA_TCSEL, reg & !0x07)?;
        }
        Ok(())
    }

    /// Clears Intel 8 Series / Lynx Point-LP HDA `CGCTL` (`0x48`, e.g. `0x2884 -> 0x0000` on
    /// Surface Pro 3 `00:1b.0`) so dynamic clock gating cannot stall controller reset or DMA.
    pub fn clear_intel_hda_cgctl(&mut self, bdf: PciBdf) -> Result<(), BusFault> {
        let reg = self.config.read_u32(bdf, PCI_REG_INTEL_HDA_CGCTL)?;
        if reg != 0 && reg != 0xFFFF_FFFF {
            self.config.write_u32(bdf, PCI_REG_INTEL_HDA_CGCTL, 0)?;
        }
        Ok(())
    }

    fn collect_matching<const N: usize>(
        &self,
        predicate: impl Fn(PciDeviceDescriptor) -> bool,
    ) -> Result<([Option<PciDeviceDescriptor>; N], usize), BusFault> {
        let mut found = [None; N];
        let mut count = 0usize;
        if N == 0 || self.end_bus < self.start_bus {
            return Ok((found, 0));
        }
        let mut bus = self.start_bus;
        loop {
            for device in 0u8..32 {
                let Some(fn0) = PciBdf::new(bus, device, 0) else {
                    continue;
                };
                let fn0_id = self.config.read_u32(fn0, PCI_REG_VENDOR_DEVICE)?;
                let fn0_vendor = (fn0_id & 0xFFFF) as u16;
                if fn0_vendor == 0xFFFF || fn0_vendor == 0x0000 {
                    continue;
                }
                let header_reg = self.config.read_u32(fn0, PCI_REG_HEADER_TYPE)?;
                let header_type = ((header_reg >> 16) & 0xFF) as u8;
                let max_fn = if (header_type & 0x80) != 0 { 8 } else { 1 };
                for function in 0u8..max_fn {
                    let Some(bdf) = PciBdf::new(bus, device, function) else {
                        continue;
                    };
                    if let Some(desc) = self.probe_function(bdf)? {
                        if predicate(desc) {
                            found[count] = Some(desc);
                            count += 1;
                            if count == N {
                                return Ok((found, count));
                            }
                        }
                    }
                }
            }
            if bus == self.end_bus {
                break;
            }
            bus += 1;
        }
        Ok((found, count))
    }

    fn find_matching(
        &self,
        predicate: impl Fn(PciDeviceDescriptor) -> bool,
    ) -> Result<Option<PciDeviceDescriptor>, BusFault> {
        if self.end_bus < self.start_bus {
            return Ok(None);
        }
        let mut bus = self.start_bus;
        loop {
            for device in 0u8..32 {
                let Some(fn0) = PciBdf::new(bus, device, 0) else {
                    continue;
                };
                let fn0_id = self.config.read_u32(fn0, PCI_REG_VENDOR_DEVICE)?;
                let fn0_vendor = (fn0_id & 0xFFFF) as u16;
                if fn0_vendor == 0xFFFF || fn0_vendor == 0x0000 {
                    continue;
                }
                let header_reg = self.config.read_u32(fn0, PCI_REG_HEADER_TYPE)?;
                let header_type = ((header_reg >> 16) & 0xFF) as u8;
                let max_fn = if (header_type & 0x80) != 0 { 8 } else { 1 };
                for function in 0u8..max_fn {
                    let Some(bdf) = PciBdf::new(bus, device, function) else {
                        continue;
                    };
                    if let Some(desc) = self.probe_function(bdf)? {
                        if predicate(desc) {
                            return Ok(Some(desc));
                        }
                    }
                }
            }
            if bus == self.end_bus {
                break;
            }
            bus += 1;
        }
        Ok(None)
    }

    /// Enables PCI Memory Space (`BIT1`) and Bus Master (`BIT2`) in the device's Command register
    /// while masking off upper 16-bit RW1C Status bits so hardware status flags are never cleared.
    pub fn enable_bus_master_mmio(&mut self, bdf: PciBdf) -> Result<u32, BusFault> {
        let current = self.config.read_u32(bdf, PCI_REG_COMMAND_STATUS)? & 0xFFFF;
        let updated = (current | PCI_CMD_MEMORY_SPACE | PCI_CMD_BUS_MASTER) & !PCI_CMD_INTX_DISABLE;
        self.config
            .write_u32(bdf, PCI_REG_COMMAND_STATUS, updated)?;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecam_scanner_discovers_eeepc_1015px_ich7m_ahci_at_00_1f_2_and_bar5() {
        let mut pci = FakePciConfigSpace::<8>::new();
        // 00:1f.0 LPC bridge marks device 0x1f as multi-function!
        assert!(pci.insert_device(
            PciBdf::new(0, 0x1f, 0).unwrap(),
            PCI_VENDOR_INTEL,
            0x27BC,
            0x06,
            0x01,
            0x00,
            0x02,
            true,
            0,
        ));
        // 00:1f.2 Intel ICH7-M SATA AHCI controller (8086:27c1) with BAR5 ABAR @ 0xF7EB_C000.
        assert!(pci.insert_device(
            PciBdf::new(0, 0x1f, 2).unwrap(),
            PCI_VENDOR_INTEL,
            PCI_DEVICE_ICH7M_AHCI,
            PCI_CLASS_MASS_STORAGE,
            PCI_SUBCLASS_SATA,
            PCI_PROGIF_AHCI,
            0x02,
            false,
            0xF7EB_C000,
        ));

        let mut scanner = PciEcamScanner::new(pci, 0, 0);
        let ahci = scanner
            .find_ahci_controller()
            .unwrap()
            .expect("expected 00:1f.2 AHCI controller");
        assert_eq!(ahci.bdf(), PciBdf::new(0, 0x1f, 2).unwrap());
        assert!(ahci.is_ahci());
        assert!(ahci.is_ich7m_ahci());
        assert_eq!(ahci.vendor_id(), 0x8086);
        assert_eq!(ahci.device_id(), 0x27C1);
        assert_eq!(ahci.bar5_phys(), 0xF7EB_C000);

        let cmd = scanner.enable_bus_master_mmio(ahci.bdf()).unwrap();
        assert_ne!(cmd & PCI_CMD_MEMORY_SPACE, 0);
        assert_ne!(cmd & PCI_CMD_BUS_MASTER, 0);
    }

    #[test]
    fn bdf_computes_exact_ecam_offset_and_rejects_out_of_range() {
        let seg = McfgSegment::new(0xE000_0000, 0, 0, 63);
        let bdf = PciBdf::new(0, 0x1f, 2).unwrap();
        // (0 << 20) | (0x1f << 15) | (2 << 12) | 0x24 = 0xFA024
        assert_eq!(bdf.ecam_offset(seg, PCI_REG_BAR5), Some(0x000F_A024));
        assert_eq!(bdf.ecam_offset(seg, 0x25), None); // unaligned
        assert_eq!(PciBdf::new(64, 0, 0).unwrap().ecam_offset(seg, 0), None);
        assert!(PciBdf::new(0, 32, 0).is_none());
        assert!(PciBdf::new(0, 0, 8).is_none());
    }

    #[test]
    fn ecam_scanner_discovers_xhci_controller_with_64bit_bar0() {
        let mut pci = FakePciConfigSpace::<8>::new();
        // Surface Pro 3 Intel 8 Series USB xHCI HC (8086:9c31) at 00:14.0 with 64-bit BAR0.
        assert!(pci.insert_bar0_device(
            PciBdf::new(0, 0x14, 0).unwrap(),
            PciIdentity::new(PCI_VENDOR_INTEL, 0x9C31),
            PciClass::new(
                PCI_CLASS_SERIAL_BUS,
                PCI_SUBCLASS_USB,
                PCI_PROGIF_XHCI,
                0x04
            ),
            0x0000_0001_F7E0_0000,
        ));

        let scanner = PciEcamScanner::new(pci, 0, 0);
        let xhci = scanner
            .find_xhci_controller()
            .unwrap()
            .expect("expected 00:14.0 xHCI controller");
        assert_eq!(xhci.bdf(), PciBdf::new(0, 0x14, 0).unwrap());
        assert!(xhci.is_xhci());
        assert!(!xhci.is_ahci());
        assert_eq!(xhci.vendor_id(), 0x8086);
        assert_eq!(xhci.device_id(), 0x9C31);
        assert_eq!(xhci.bar0_phys(), 0x0000_0001_F7E0_0000);
    }

    #[test]
    fn ecam_scanner_discovers_pci_mode_lpss_i2c_and_wakes_d3hot_to_d0() {
        let mut pci = FakePciConfigSpace::<8>::new();
        // 00:15.0 LPSS DMA marks slot 0x15 as multi-function.
        assert!(pci.insert_device(
            PciBdf::new(0, 0x15, 0).unwrap(),
            PCI_VENDOR_INTEL,
            0x9C60,
            0x08,
            0x01,
            0x00,
            0x04,
            true,
            0,
        ));
        let i2c1_bdf = PciBdf::new(0, 0x15, 2).unwrap();
        assert!(pci.insert_bar0_device(
            i2c1_bdf,
            PciIdentity::new(PCI_VENDOR_INTEL, PCI_DEVICE_LPT_LP_I2C1),
            PciClass::new(PCI_CLASS_SERIAL_BUS, 0x80, 0x00, 0x04),
            0xFE10_5000,
        ));
        // Simulate firmware leaving LPSS I2C1 in D3hot (`PMCSR[1:0] = 0b11`).
        pci.write_u32(i2c1_bdf, PCI_REG_PMCSR, 0x0008_0003).unwrap();

        let mut scanner = PciEcamScanner::new(pci, 0, 0);
        let (found, count) = scanner.find_lpss_i2c_controllers().unwrap();
        assert_eq!(count, 1);
        let dev = found[0].expect("LPSS I2C1");
        assert!(dev.is_intel_lpss_i2c());
        assert_eq!(dev.intel_lpss_i2c_bus_index(), Some(1));
        assert_eq!(dev.bar0_phys(), 0xFE10_5000);

        scanner.wake_d0(dev.bdf()).unwrap();
        let pmcsr = scanner.config().read_u32(dev.bdf(), PCI_REG_PMCSR).unwrap();
        assert_eq!(pmcsr & 0x3, 0);
    }

    #[test]
    fn ecam_scanner_discovers_dual_surface_pro3_hda_wakes_pm_d3hot_and_clears_tcsel() {
        let mut pci = FakePciConfigSpace::<8>::new();
        let hdmi_bdf = PciBdf::new(0, 0x03, 0).unwrap();
        let pch_bdf = PciBdf::new(0, 0x1b, 0).unwrap();

        // 00:03.0 Haswell-ULT Display Audio (HDMI/DP only, 8086:0a0c, BAR0 = 0xC061_4000).
        assert!(pci.insert_bar0_device(
            hdmi_bdf,
            PciIdentity::new(PCI_VENDOR_INTEL, 0x0A0C),
            PciClass::new(PCI_CLASS_MULTIMEDIA, PCI_SUBCLASS_HDA, 0x00, 0x09),
            0xC061_4000,
        ));
        // 00:1b.0 Lynx Point-LP PCH HDA (Realtek ALC288, 8086:9c20, BAR0 = 0xC061_0000).
        assert!(pci.insert_bar0_device(
            pch_bdf,
            PciIdentity::new(PCI_VENDOR_INTEL, 0x9C20),
            PciClass::new(PCI_CLASS_MULTIMEDIA, PCI_SUBCLASS_HDA, 0x00, 0x04),
            0xC061_0000,
        ));

        // Model Surface Pro 3 00:1b.0 PCI config: Cap+ status bit, cap ptr 0x50 -> PM cap 0x01
        // (next 0x60), PMCSR @ 0x54 = 0x0103 (D3hot + PME_En), and non-zero TCSEL @ 0x44 = 0x07.
        pci.write_u32(pch_bdf, PCI_REG_COMMAND_STATUS, PCI_STATUS_CAP_LIST)
            .unwrap();
        pci.write_u32(pch_bdf, PCI_REG_CAP_PTR, 0x50).unwrap();
        pci.write_u32(pch_bdf, 0x50, 0xC843_6000 | u32::from(PCI_CAP_ID_PM))
            .unwrap();
        pci.write_u32(pch_bdf, 0x54, 0x0103).unwrap();
        pci.write_u32(pch_bdf, PCI_REG_INTEL_HDA_TCSEL, 0x07)
            .unwrap();
        pci.write_u32(pch_bdf, PCI_REG_INTEL_HDA_CGCTL, 0x0000_2884)
            .unwrap();

        let mut scanner = PciEcamScanner::new(pci, 0, 0);
        let (found, count) = scanner.find_hda_controllers().unwrap();
        assert_eq!(count, 2);
        let hdmi = found[0].expect("00:03.0 HDMI HDA");
        let pch = found[1].expect("00:1b.0 PCH HDA");
        assert_eq!(hdmi.bdf(), hdmi_bdf);
        assert_eq!(hdmi.device_id(), 0x0A0C);
        assert_eq!(hdmi.bar0_phys(), 0xC061_4000);
        assert_eq!(pch.bdf(), pch_bdf);
        assert_eq!(pch.device_id(), 0x9C20);
        assert_eq!(pch.bar0_phys(), 0xC061_0000);

        // First wake transitions D3hot -> D0 and returns true; second call sees D0 and returns false.
        assert!(scanner.wake_pm_cap_d0(pch_bdf).unwrap());
        assert_eq!(scanner.config().read_u32(pch_bdf, 0x54).unwrap(), 0x0100);
        assert!(!scanner.wake_pm_cap_d0(pch_bdf).unwrap());

        // TCSEL[2:0] clears cleanly to TC0 while preserving upper bits, and CGCTL clears to 0.
        scanner.clear_intel_hda_tcsel(pch_bdf).unwrap();
        assert_eq!(
            scanner
                .config()
                .read_u32(pch_bdf, PCI_REG_INTEL_HDA_TCSEL)
                .unwrap()
                & 0x07,
            0
        );
        scanner.clear_intel_hda_cgctl(pch_bdf).unwrap();
        assert_eq!(
            scanner
                .config()
                .read_u32(pch_bdf, PCI_REG_INTEL_HDA_CGCTL)
                .unwrap(),
            0
        );
    }
}
