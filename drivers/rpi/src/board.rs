//! Raspberry Pi 3 (BCM2837), Pi 4 (BCM2711), and Pi 5 (BCM2712 / RP1) board topologies and
//! physical-to-bus DMA address translation.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Elegant Objects design:
//! - [`RpiModel`] & [`BoardProfile`] encapsulate per-generation MMIO apertures, pull-resistor
//!   register styles, VideoCore DMA bus aliases, and IOMMU availability.
//! - [`BusAddressMap`] translates CPU physical addresses into DMA/VideoCore bus addresses with
//!   composable decorators ([`BoundedBusMap`], [`CountedBusMap`]) and fail-fast [`FakeBusMap`].

use core::cell::Cell;
use core::fmt;

/// Supported Raspberry Pi hardware generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RpiModel {
    /// Raspberry Pi Zero Rev 1.3 (`BCM2835`, 32-bit ARMv6, peripherals at `0x2000_0000`).
    PiZero,
    /// Raspberry Pi 3 Model B / B+ / Zero 2 W (`BCM2837`, peripherals at `0x3F00_0000`).
    Pi3B,
    /// Raspberry Pi 4 Model B / Pi 400 / CM4 (`BCM2711`, peripherals at `0xFE00_0000`, GIC-400).
    Pi4B,
    /// Raspberry Pi 5 (`BCM2712` + `RP1` PCIe southbridge, IOMMU-capable).
    Pi5,
}

impl fmt::Display for RpiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PiZero => f.write_str("Raspberry Pi Zero Rev 1.3 (BCM2835)"),
            Self::Pi3B => f.write_str("Raspberry Pi 3 (BCM2837)"),
            Self::Pi4B => f.write_str("Raspberry Pi 4 (BCM2711)"),
            Self::Pi5 => f.write_str("Raspberry Pi 5 (BCM2712 + RP1)"),
        }
    }
}

/// Hardware pull-up / pull-down resistor programming architecture of a Raspberry Pi generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpioPullArchitecture {
    /// BCM2835/BCM2837 legacy two-step `GPPUD` + `GPPUDCLK0/1` sequence (Pi 3).
    Bcm2835Legacy,
    /// BCM2711 direct 2-bit-per-pin `GPIO_PUP_PDN_CNTRL_REG0..3` registers (Pi 4).
    Bcm2711Direct,
    /// RP1 southbridge `PADS_BANK0` per-pin pad control registers (Pi 5).
    Rp1PadControl,
}

/// Hardware IOMMU / SMMU enforcement availability on a Raspberry Pi generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IommuSupport {
    /// No hardware IOMMU (`Pi 3` / `Pi 4`): drivers must compile with `#![forbid(unsafe_code)]`.
    Absent,
    /// Hardware IOMMU present (`Pi 5` BCM2712): page-table DMA isolation available.
    Present,
}

/// Immutable hardware topology descriptor for Raspberry Pi 3, 4, or 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardProfile {
    model: RpiModel,
    peripheral_base: u64,
    gpio_base: u64,
    mailbox_base: u64,
    dma_base: u64,
    emmc_base: u64,
    uart0_base: u64,
    gpio_pull: GpioPullArchitecture,
    max_gpio_pins: u8,
    dma_bus_alias: u64,
    dma_channels: u8,
    iommu: IommuSupport,
}

impl BoardProfile {
    /// Code-free primary constructor binding all immutable board topology fields.
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub const fn new(
        model: RpiModel,
        peripheral_base: u64,
        gpio_base: u64,
        mailbox_base: u64,
        dma_base: u64,
        emmc_base: u64,
        uart0_base: u64,
        gpio_pull: GpioPullArchitecture,
        max_gpio_pins: u8,
        dma_bus_alias: u64,
        dma_channels: u8,
        iommu: IommuSupport,
    ) -> Self {
        Self {
            model,
            peripheral_base,
            gpio_base,
            mailbox_base,
            dma_base,
            emmc_base,
            uart0_base,
            gpio_pull,
            max_gpio_pins,
            dma_bus_alias,
            dma_channels,
            iommu,
        }
    }

    /// Secondary constructor for Raspberry Pi Zero Rev 1.3 (`BCM2835`, 32-bit ARMv6).
    #[must_use]
    pub const fn pi_zero() -> Self {
        Self::new(
            RpiModel::PiZero,
            0x2000_0000,
            0x2020_0000,
            0x2000_b880,
            0x2000_7000,
            0x2030_0000,
            0x2020_1000,
            GpioPullArchitecture::Bcm2835Legacy,
            54,
            0x4000_0000,
            15,
            IommuSupport::Absent,
        )
    }

    /// Secondary constructor for Raspberry Pi 3 (`BCM2837`).
    #[must_use]
    pub const fn pi3b() -> Self {
        Self::new(
            RpiModel::Pi3B,
            0x3f00_0000,
            0x3f20_0000,
            0x3f00_b880,
            0x3f00_7000,
            0x3f30_0000,
            0x3f20_1000,
            GpioPullArchitecture::Bcm2835Legacy,
            54,
            0xc000_0000,
            15,
            IommuSupport::Absent,
        )
    }

    /// Secondary constructor for Raspberry Pi 4 (`BCM2711`).
    #[must_use]
    pub const fn pi4b() -> Self {
        Self::new(
            RpiModel::Pi4B,
            0xfe00_0000,
            0xfe20_0000,
            0xfe00_b880,
            0xfe00_7000,
            0xfe34_0000,
            0xfe20_1000,
            GpioPullArchitecture::Bcm2711Direct,
            58,
            0xc000_0000,
            15,
            IommuSupport::Absent,
        )
    }

    /// Secondary constructor for Raspberry Pi 5 (`BCM2712` + `RP1`).
    #[must_use]
    pub const fn pi5() -> Self {
        Self::new(
            RpiModel::Pi5,
            0x10_7c00_0000,
            0x1f_000d_0000,
            0x10_7c01_3880,
            0x10_0001_0000,
            0x10_00ff_f000,
            0x1f_0003_0000,
            GpioPullArchitecture::Rp1PadControl,
            28,
            0x0000_0000,
            12,
            IommuSupport::Present,
        )
    }

    /// Resolves a [`BoardProfile`] from a [`RpiModel`].
    #[must_use]
    pub const fn for_model(model: RpiModel) -> Self {
        match model {
            RpiModel::PiZero => Self::pi_zero(),
            RpiModel::Pi3B => Self::pi3b(),
            RpiModel::Pi4B => Self::pi4b(),
            RpiModel::Pi5 => Self::pi5(),
        }
    }

    /// Infers a [`BoardProfile`] from a Devicetree `model` or `compatible` string.
    #[must_use]
    pub fn from_fdt_model(label: &str) -> Option<Self> {
        if label.contains("Pi 5") || label.contains("bcm2712") {
            Some(Self::pi5())
        } else if label.contains("Pi 4") || label.contains("bcm2711") {
            Some(Self::pi4b())
        } else if label.contains("Pi 3") || label.contains("bcm2837") {
            Some(Self::pi3b())
        } else if label.contains("Pi Zero") || label.contains("bcm2835") {
            Some(Self::pi_zero())
        } else {
            None
        }
    }

    /// Hardware generation.
    #[must_use]
    pub const fn model(self) -> RpiModel {
        self.model
    }

    /// Base physical MMIO address of the primary peripheral window.
    #[must_use]
    pub const fn peripheral_base(self) -> u64 {
        self.peripheral_base
    }

    /// Physical MMIO base of the GPIO register bank.
    #[must_use]
    pub const fn gpio_base(self) -> u64 {
        self.gpio_base
    }

    /// Physical MMIO base of the VideoCore Property Mailbox (`MBOX0`).
    #[must_use]
    pub const fn mailbox_base(self) -> u64 {
        self.mailbox_base
    }

    /// Physical MMIO base of the central SoC DMA controller.
    #[must_use]
    pub const fn dma_base(self) -> u64 {
        self.dma_base
    }

    /// Physical MMIO base of the primary SD / EMMC2 controller.
    #[must_use]
    pub const fn emmc_base(self) -> u64 {
        self.emmc_base
    }

    /// Physical MMIO base of PL011 UART0.
    #[must_use]
    pub const fn uart0_base(self) -> u64 {
        self.uart0_base
    }

    /// GPIO pull-resistor register programming style.
    #[must_use]
    pub const fn gpio_pull(self) -> GpioPullArchitecture {
        self.gpio_pull
    }

    /// Total GPIO pins in the primary bank (`54` on Pi 3, `58` on Pi 4, `28` on Pi 5 RP1 bank 0).
    #[must_use]
    pub const fn max_gpio_pins(self) -> u8 {
        self.max_gpio_pins
    }

    /// VideoCore bus address alias (`0xC000_0000` on Pi 3/4, `0` on Pi 5).
    #[must_use]
    pub const fn dma_bus_alias(self) -> u64 {
        self.dma_bus_alias
    }

    /// Number of hardware DMA channels exposed by the SoC DMA engine.
    #[must_use]
    pub const fn dma_channels(self) -> u8 {
        self.dma_channels
    }

    /// Whether hardware IOMMU enforcement is present on this board.
    #[must_use]
    pub const fn iommu(self) -> IommuSupport {
        self.iommu
    }

    /// Physical MMIO base of the VideoCore IV `HD` audio/MAI block (`0x2080_8000` on Pi Zero,
    /// `0x3f80_8000` on Pi 3), or `None` on VC5/VC6 boards with a different register layout.
    #[must_use]
    pub const fn vc4_hd_base(self) -> Option<u64> {
        match self.model {
            RpiModel::PiZero | RpiModel::Pi3B => Some(self.peripheral_base + 0x0080_8000),
            RpiModel::Pi4B | RpiModel::Pi5 => None,
        }
    }

    /// Physical MMIO base of the VideoCore IV `HDMI` core block (`0x2090_2000` on Pi Zero,
    /// `0x3f90_2000` on Pi 3), or `None` on VC5/VC6 boards with a different register layout.
    #[must_use]
    pub const fn vc4_hdmi_base(self) -> Option<u64> {
        match self.model {
            RpiModel::PiZero | RpiModel::Pi3B => Some(self.peripheral_base + 0x0090_2000),
            RpiModel::Pi4B | RpiModel::Pi5 => None,
        }
    }

    /// VideoCore legacy 32-bit bus address of `HDMI_MAI_DATA` (`0x7e80_8020`) targeted by SoC DMA
    /// transfers paced by `Dreq::HdmiAudio` (`17` on BCM2835/BCM2837).
    #[must_use]
    pub const fn vc4_hdmi_mai_data_bus_addr(self) -> Option<u32> {
        match self.model {
            RpiModel::PiZero | RpiModel::Pi3B => Some(0x7e80_8020),
            RpiModel::Pi4B | RpiModel::Pi5 => None,
        }
    }
}

/// Typed bus-address translation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusMapFault {
    /// Physical address is outside the permitted RAM window `[base .. end)`.
    OutOfBounds { phys: u64, base: u64, end: u64 },
    /// Translated address exceeds the 32-bit VideoCore / legacy DMA bus width.
    Exceeds32BitBus(u64),
    /// Address does not satisfy the required hardware alignment (e.g. 16-byte mailbox, 32-byte CB).
    Misaligned { addr: u64, alignment: u64 },
    /// Fault injected by a test fake.
    SimulatedFailure,
}

impl fmt::Display for BusMapFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { phys, base, end } => {
                write!(
                    f,
                    "physical address {phys:#x} outside permitted DMA window {base:#x}..{end:#x}"
                )
            }
            Self::Exceeds32BitBus(phys) => {
                write!(f, "physical address {phys:#x} exceeds 32-bit VideoCore bus")
            }
            Self::Misaligned { addr, alignment } => {
                write!(f, "address {addr:#x} is not {alignment}-byte aligned")
            }
            Self::SimulatedFailure => f.write_str("simulated bus address translation failure"),
        }
    }
}

/// Validated hardware DMA / VideoCore bus address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BusAddress(u64);

impl BusAddress {
    /// Code-free primary constructor wrapping a validated bus address.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Full 64-bit bus address.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Narrow 32-bit bus address if it fits within `u32`.
    #[must_use]
    pub fn as_u32(self) -> Option<u32> {
        u32::try_from(self.0).ok()
    }
}

/// Contract translating CPU physical addresses into peripheral DMA / VideoCore bus addresses.
pub trait BusAddressMap {
    /// Translates `phys` into a hardware [`BusAddress`], validating bus width and alignment.
    fn to_bus_addr(&self, phys: u64, alignment: u64) -> Result<BusAddress, BusMapFault>;
}

/// Pi 3 / Pi 4 VideoCore uncached L2-bypass bus alias map (`phys | 0xC000_0000`, low 1 GiB).
#[derive(Clone, Copy, Debug)]
pub struct BcmBusAliasMap {
    alias: u64,
}

impl BcmBusAliasMap {
    /// Primary code-free constructor binding the VideoCore bus alias.
    #[must_use]
    pub const fn new(alias: u64) -> Self {
        Self { alias }
    }

    /// Secondary constructor for standard Pi 3 / Pi 4 uncached L2-bypass alias (`0xC000_0000`).
    #[must_use]
    pub const fn uncached() -> Self {
        Self::new(0xc000_0000)
    }
}

impl BusAddressMap for BcmBusAliasMap {
    fn to_bus_addr(&self, phys: u64, alignment: u64) -> Result<BusAddress, BusMapFault> {
        if alignment > 1 && !phys.is_multiple_of(alignment) {
            return Err(BusMapFault::Misaligned {
                addr: phys,
                alignment,
            });
        }
        // VideoCore peripheral bus aperture (`0x7E00_0000..0x7F00_0000`) passes through directly
        // for DREQ-paced peripheral FIFO DMA transfers (e.g., EMMC, PL011, SPI).
        if (0x7e00_0000..0x7f00_0000).contains(&phys) {
            return Ok(BusAddress::new(phys));
        }
        if phys >= 0x4000_0000 {
            return Err(BusMapFault::Exceeds32BitBus(phys));
        }
        Ok(BusAddress::new(phys | self.alias))
    }
}

/// Pi 5 direct 40-bit coherent DMA bus map (`bus_addr == phys`).
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectBusMap;

impl DirectBusMap {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl BusAddressMap for DirectBusMap {
    fn to_bus_addr(&self, phys: u64, alignment: u64) -> Result<BusAddress, BusMapFault> {
        if alignment > 1 && !phys.is_multiple_of(alignment) {
            return Err(BusMapFault::Misaligned {
                addr: phys,
                alignment,
            });
        }
        Ok(BusAddress::new(phys))
    }
}

/// Decorator confining [`BusAddressMap`] translations strictly to `[base .. end)`.
#[derive(Clone, Copy, Debug)]
pub struct BoundedBusMap<M> {
    origin: M,
    base: u64,
    end: u64,
}

impl<M> BoundedBusMap<M> {
    /// Primary code-free constructor wrapping `origin` with permitted physical window `[base .. end)`.
    #[must_use]
    pub const fn new(origin: M, base: u64, end: u64) -> Self {
        Self { origin, base, end }
    }

    /// Underlying [`BusAddressMap`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: BusAddressMap> BusAddressMap for BoundedBusMap<M> {
    fn to_bus_addr(&self, phys: u64, alignment: u64) -> Result<BusAddress, BusMapFault> {
        if phys < self.base || phys >= self.end {
            return Err(BusMapFault::OutOfBounds {
                phys,
                base: self.base,
                end: self.end,
            });
        }
        self.origin.to_bus_addr(phys, alignment)
    }
}

/// Telemetry decorator counting successful and rejected [`BusAddressMap`] translations.
#[derive(Debug)]
pub struct CountedBusMap<M> {
    origin: M,
    translated: Cell<u64>,
    rejected: Cell<u64>,
}

impl<M> CountedBusMap<M> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self {
            origin,
            translated: Cell::new(0),
            rejected: Cell::new(0),
        }
    }

    /// Number of successful address translations.
    #[must_use]
    pub fn translated(&self) -> u64 {
        self.translated.get()
    }

    /// Number of rejected address translations.
    #[must_use]
    pub fn rejected(&self) -> u64 {
        self.rejected.get()
    }

    /// Underlying [`BusAddressMap`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: BusAddressMap> BusAddressMap for CountedBusMap<M> {
    fn to_bus_addr(&self, phys: u64, alignment: u64) -> Result<BusAddress, BusMapFault> {
        match self.origin.to_bus_addr(phys, alignment) {
            Ok(addr) => {
                self.translated.set(self.translated.get().saturating_add(1));
                Ok(addr)
            }
            Err(err) => {
                self.rejected.set(self.rejected.get().saturating_add(1));
                Err(err)
            }
        }
    }
}

/// First-class fake [`BusAddressMap`] shipped alongside the contract for deterministic tests.
#[derive(Clone, Copy, Debug)]
pub struct FakeBusMap {
    outcome: Result<BusAddress, BusMapFault>,
}

impl FakeBusMap {
    /// Primary code-free constructor binding a scripted `outcome`.
    #[must_use]
    pub const fn with_outcome(outcome: Result<BusAddress, BusMapFault>) -> Self {
        Self { outcome }
    }

    /// Secondary constructor returning a fixed `bus_addr`.
    #[must_use]
    pub const fn fixed(bus_addr: u64) -> Self {
        Self::with_outcome(Ok(BusAddress::new(bus_addr)))
    }

    /// Secondary constructor failing every translation with [`BusMapFault::SimulatedFailure`].
    #[must_use]
    pub const fn failing() -> Self {
        Self::with_outcome(Err(BusMapFault::SimulatedFailure))
    }
}

impl BusAddressMap for FakeBusMap {
    fn to_bus_addr(&self, _phys: u64, _alignment: u64) -> Result<BusAddress, BusMapFault> {
        self.outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_profiles_capture_pi3_pi4_and_pi5_hardware_differences() {
        let pi3 = BoardProfile::pi3b();
        let pi4 = BoardProfile::pi4b();
        let pi5 = BoardProfile::pi5();

        assert_eq!(pi3.peripheral_base(), 0x3f00_0000);
        assert_eq!(pi3.gpio_pull(), GpioPullArchitecture::Bcm2835Legacy);
        assert_eq!(pi3.iommu(), IommuSupport::Absent);

        assert_eq!(pi4.peripheral_base(), 0xfe00_0000);
        assert_eq!(pi4.gpio_pull(), GpioPullArchitecture::Bcm2711Direct);
        assert_eq!(pi4.emmc_base(), 0xfe34_0000);
        assert_eq!(pi4.iommu(), IommuSupport::Absent);

        assert_eq!(pi5.peripheral_base(), 0x10_7c00_0000);
        assert_eq!(pi5.gpio_pull(), GpioPullArchitecture::Rp1PadControl);
        assert_eq!(pi5.iommu(), IommuSupport::Present);

        assert_eq!(
            BoardProfile::from_fdt_model("Raspberry Pi 4 Model B Rev 1.4"),
            Some(pi4)
        );
        assert_eq!(
            BoardProfile::from_fdt_model("Raspberry Pi 5 Model B"),
            Some(pi5)
        );
        assert_eq!(
            BoardProfile::from_fdt_model("Raspberry Pi 3 Model B+"),
            Some(pi3)
        );
        assert_eq!(BoardProfile::from_fdt_model("linux,dummy-virt"), None);
    }

    #[test]
    fn bcm_and_bounded_bus_maps_validate_alignment_width_and_window() {
        let map = CountedBusMap::new(BoundedBusMap::new(
            BcmBusAliasMap::uncached(),
            0x0010_0000,
            0x0100_0000,
        ));

        let bus = map.to_bus_addr(0x0020_0000, 32).unwrap();
        assert_eq!(bus.raw(), 0xc020_0000);
        assert_eq!(bus.as_u32(), Some(0xc020_0000));
        assert_eq!(map.translated(), 1);

        // VideoCore peripheral FIFO bus address passes through directly
        assert_eq!(
            BcmBusAliasMap::uncached()
                .to_bus_addr(0x7e34_0020, 4)
                .unwrap(),
            BusAddress::new(0x7e34_0020)
        );

        assert_eq!(
            map.to_bus_addr(0x0020_0004, 32),
            Err(BusMapFault::Misaligned {
                addr: 0x0020_0004,
                alignment: 32
            })
        );
        assert_eq!(
            map.to_bus_addr(0x0200_0000, 32),
            Err(BusMapFault::OutOfBounds {
                phys: 0x0200_0000,
                base: 0x0010_0000,
                end: 0x0100_0000,
            })
        );
        assert_eq!(
            BcmBusAliasMap::uncached().to_bus_addr(0x4000_0000, 16),
            Err(BusMapFault::Exceeds32BitBus(0x4000_0000))
        );
        assert_eq!(
            DirectBusMap::new().to_bus_addr(0x1_0000_0000, 32).unwrap(),
            BusAddress::new(0x1_0000_0000)
        );
        assert_eq!(
            FakeBusMap::failing().to_bus_addr(0, 16),
            Err(BusMapFault::SimulatedFailure)
        );
    }
}
