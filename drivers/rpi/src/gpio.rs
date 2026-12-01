//! Raspberry Pi GPIO drivers for Pi 3 (`BCM2837`), Pi 4 (`BCM2711`), and Pi 5 (`RP1`) with
//! capability-confining Elegant Objects decorators.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero heap allocation.

use core::cell::Cell;
use core::fmt;
use core::hint::spin_loop;

use crate::mmio::RpiMmioBus;

/// BCM2835 / BCM2711 GPIO register byte offsets.
pub mod bcm_reg {
    /// Function Select 0..5 (`GPFSEL0`..`GPFSEL5`, 10 pins per 32-bit word, 3 bits per pin).
    pub const GPFSEL0: usize = 0x00;
    /// Pin Output Set 0 (`GPSET0`, pins 0..31).
    pub const GPSET0: usize = 0x1c;
    /// Pin Output Clear 0 (`GPCLR0`, pins 0..31).
    pub const GPCLR0: usize = 0x28;
    /// Pin Level 0 (`GPLEV0`, pins 0..31).
    pub const GPLEV0: usize = 0x34;
    /// Legacy BCM2835/BCM2837 Pull-Up/Down Enable (`GPPUD`).
    pub const GPPUD: usize = 0x94;
    /// Legacy BCM2835/BCM2837 Pull-Up/Down Enable Clock 0 (`GPPUDCLK0`).
    pub const GPPUDCLK0: usize = 0x98;
    /// BCM2711 (Pi 4) direct Pull-Up/Down Control Register 0 (`GPIO_PUP_PDN_CNTRL_REG0`).
    pub const GPIO_PUP_PDN_CNTRL0: usize = 0xe4;
}

/// Raspberry Pi 5 RP1 GPIO `IO_BANK0` & `RIO` register offsets (within a mapped RP1 GPIO window).
pub mod rp1_reg {
    /// Stride between `GPIOx_STATUS` / `GPIOx_CTRL` pairs in `IO_BANK0`.
    pub const IO_PIN_STRIDE: usize = 0x08;
    /// Offset of `GPIOx_CTRL` within each pin's 8-byte `IO_BANK0` pair.
    pub const IO_CTRL_OFFSET: usize = 0x04;
    /// RP1 `RIO` atomic output register base (placed at `+0x200` in our normalized RP1 aperture).
    pub const RIO_OUT: usize = 0x200;
    /// RP1 `RIO` output-enable register.
    pub const RIO_OE: usize = 0x204;
    /// RP1 `RIO` input level register.
    pub const RIO_IN: usize = 0x208;
    /// RP1 `RIO` atomic bit-set offset (`RIO_OUT_SET`).
    pub const RIO_OUT_SET: usize = 0x210;
    /// RP1 `RIO` atomic bit-clear offset (`RIO_OUT_CLR`).
    pub const RIO_OUT_CLR: usize = 0x214;
    /// RP1 `RIO` atomic output-enable set offset (`RIO_OE_SET`).
    pub const RIO_OE_SET: usize = 0x218;
    /// RP1 `RIO` atomic output-enable clear offset (`RIO_OE_CLR`).
    pub const RIO_OE_CLR: usize = 0x21c;
    /// RP1 `PADS_BANK0` per-pin pad control base (`+0x300`, 4 bytes per pin).
    pub const PADS_BASE: usize = 0x300;
    /// RP1 pad control bit: Pull-Down Enable (`PDE`, bit 2).
    pub const PAD_PDE: u32 = 1 << 2;
    /// RP1 pad control bit: Pull-Up Enable (`PUE`, bit 3).
    pub const PAD_PUE: u32 = 1 << 3;
    /// RP1 `IO_BANK0` `FUNCSEL` value selecting Registered I/O (`RIO = 5`).
    pub const FUNCSEL_RIO: u32 = 5;
}

const MAX_PIN_NUMBER: u8 = 57;

/// Validated Raspberry Pi GPIO pin identifier (`0..=57`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GpioPin(u8);

impl GpioPin {
    /// Constructs a validated [`GpioPin`] if `number <= 57`.
    #[must_use]
    pub const fn new(number: u8) -> Option<Self> {
        if number <= MAX_PIN_NUMBER {
            Some(Self(number))
        } else {
            None
        }
    }

    /// Raw numeric pin index.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// Single-bit [`PinMask`] containing strictly this pin.
    #[must_use]
    pub const fn mask(self) -> PinMask {
        PinMask::from_bits(1_u64 << self.0)
    }
}

/// Capability bitmask confining a GPIO driver to an explicit subset of pins (`0..=57`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PinMask(u64);

impl PinMask {
    /// Empty mask granting access to zero pins.
    pub const EMPTY: Self = Self(0);

    /// Primary code-free constructor wrapping a raw 64-bit pin bitmask.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    /// Secondary constructor granting a single [`GpioPin`].
    #[must_use]
    pub const fn single(pin: GpioPin) -> Self {
        Self::from_bits(1_u64 << pin.number())
    }

    /// Returns the union of `self` and `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` when `pin` is permitted by this mask.
    #[must_use]
    pub const fn permits(self, pin: GpioPin) -> bool {
        (self.0 & (1_u64 << pin.number())) != 0
    }

    /// Raw 64-bit mask representation.
    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }
}

/// Pin multiplexing function mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PinFunction {
    /// Digital input.
    Input,
    /// Digital push-pull output.
    Output,
    /// Alternate peripheral function 0 (e.g., PL011 UART0 on pins 14/15).
    Alt0,
    /// Alternate peripheral function 1.
    Alt1,
    /// Alternate peripheral function 2.
    Alt2,
    /// Alternate peripheral function 3.
    Alt3,
    /// Alternate peripheral function 4.
    Alt4,
    /// Alternate peripheral function 5 (e.g., Mini UART on pins 14/15).
    Alt5,
}

impl PinFunction {
    /// 3-bit BCM2835 / BCM2711 `GPFSEL` encoding.
    #[must_use]
    pub const fn bcm_fsel_bits(self) -> u32 {
        match self {
            Self::Input => 0b000,
            Self::Output => 0b001,
            Self::Alt0 => 0b100,
            Self::Alt1 => 0b101,
            Self::Alt2 => 0b110,
            Self::Alt3 => 0b111,
            Self::Alt4 => 0b011,
            Self::Alt5 => 0b010,
        }
    }

    /// RP1 `IO_BANK0` `FUNCSEL` 5-bit encoding (`RIO = 5` for digital Input/Output).
    #[must_use]
    pub const fn rp1_funcsel(self) -> u32 {
        match self {
            Self::Input | Self::Output => rp1_reg::FUNCSEL_RIO,
            Self::Alt0 => 0,
            Self::Alt1 => 1,
            Self::Alt2 => 2,
            Self::Alt3 => 3,
            Self::Alt4 => 4,
            Self::Alt5 => 6,
        }
    }
}

/// Internal pull-up / pull-down resistor bias state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PinPull {
    /// Floating (no internal pull resistor).
    None,
    /// Internal pull-up resistor enabled.
    PullUp,
    /// Internal pull-down resistor enabled.
    PullDown,
}

/// Digital logic level on a GPIO pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PinLevel {
    /// Logic low (`0 V`).
    Low,
    /// Logic high (`3.3 V`).
    High,
}

/// Typed failure returned by [`GpioController`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpioFault {
    /// Pin index exceeds the hardware bank's maximum pin count.
    PinOutOfRange { pin: u8, max_pins: u8 },
    /// Pin is outside the driver's granted [`PinMask`] capability.
    PinNotAllowed(u8),
    /// Mutation attempted through a [`ReadOnlyGpio`] decorator.
    WriteDenied,
}

impl fmt::Display for GpioFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PinOutOfRange { pin, max_pins } => {
                write!(f, "GPIO pin {pin} out of range (max {max_pins})")
            }
            Self::PinNotAllowed(pin) => write!(f, "GPIO pin {pin} denied by PinMask capability"),
            Self::WriteDenied => f.write_str("GPIO mutation denied by ReadOnlyGpio"),
        }
    }
}

/// Hardware-blind Raspberry Pi GPIO controller contract.
pub trait GpioController {
    /// Configures `pin` multiplexing mode (`Input`, `Output`, `Alt0`..`Alt5`).
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault>;

    /// Configures internal pull-up / pull-down bias for `pin`.
    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault>;

    /// Drives output logic `level` onto `pin`.
    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault>;

    /// Samples the live digital logic level of `pin`.
    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault>;
}

/// Pull-resistor register layout supported by [`BcmGpio`] (makes Pi 5 RP1 unrepresentable here).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BcmPullStyle {
    /// BCM2835 / BCM2837 legacy two-step `GPPUD` + `GPPUDCLK0/1` sequence (Pi 3).
    LegacyGppud,
    /// BCM2711 direct 2-bit-per-pin `GPIO_PUP_PDN_CNTRL_REG0..3` registers (Pi 4).
    DirectPupPdn,
}

/// Hardware GPIO driver for Raspberry Pi 3 (`BCM2837`) and Raspberry Pi 4 (`BCM2711`).
pub struct BcmGpio<B> {
    bus: B,
    max_pins: u8,
    pull_style: BcmPullStyle,
}

impl<B> BcmGpio<B> {
    /// Primary code-free constructor binding `bus`, `max_pins`, and `pull_style`.
    #[must_use]
    pub const fn new(bus: B, max_pins: u8, pull_style: BcmPullStyle) -> Self {
        Self {
            bus,
            max_pins,
            pull_style,
        }
    }

    /// Secondary constructor for Raspberry Pi 3 (`BCM2837`, 54 pins, legacy `GPPUD`).
    #[must_use]
    pub const fn pi3(bus: B) -> Self {
        Self::new(bus, 54, BcmPullStyle::LegacyGppud)
    }

    /// Secondary constructor for Raspberry Pi 4 (`BCM2711`, 58 pins, direct `PUP_PDN_CNTRL`).
    #[must_use]
    pub const fn pi4(bus: B) -> Self {
        Self::new(bus, 58, BcmPullStyle::DirectPupPdn)
    }

    /// Shared reference to the underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    /// Mutable reference to the underlying [`RpiMmioBus`].
    pub fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    fn validate_pin(&self, pin: GpioPin) -> Result<usize, GpioFault> {
        if pin.number() >= self.max_pins {
            return Err(GpioFault::PinOutOfRange {
                pin: pin.number(),
                max_pins: self.max_pins,
            });
        }
        Ok(usize::from(pin.number()))
    }
}

impl<B: RpiMmioBus> GpioController for BcmGpio<B> {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        let reg_offset = bcm_reg::GPFSEL0 + (idx / 10) * 4;
        let shift = (idx % 10) * 3;
        let current = self.bus.read_u32(reg_offset);
        let cleared = current & !(0b111_u32 << shift);
        let updated = cleared | (func.bcm_fsel_bits() << shift);
        self.bus.write_u32(reg_offset, updated);
        Ok(())
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        match self.pull_style {
            BcmPullStyle::LegacyGppud => {
                let code = match pull {
                    PinPull::None => 0b00_u32,
                    PinPull::PullDown => 0b01_u32,
                    PinPull::PullUp => 0b10_u32,
                };
                let clk_offset = bcm_reg::GPPUDCLK0 + (idx / 32) * 4;
                let bit = 1_u32 << (idx % 32);
                self.bus.write_u32(bcm_reg::GPPUD, code);
                for _ in 0..150 {
                    spin_loop();
                }
                self.bus.write_u32(clk_offset, bit);
                for _ in 0..150 {
                    spin_loop();
                }
                self.bus.write_u32(bcm_reg::GPPUD, 0);
                self.bus.write_u32(clk_offset, 0);
            }
            BcmPullStyle::DirectPupPdn => {
                let code = match pull {
                    PinPull::None => 0b00_u32,
                    PinPull::PullUp => 0b01_u32,
                    PinPull::PullDown => 0b10_u32,
                };
                let reg_offset = bcm_reg::GPIO_PUP_PDN_CNTRL0 + (idx / 16) * 4;
                let shift = (idx % 16) * 2;
                let current = self.bus.read_u32(reg_offset);
                let updated = (current & !(0b11_u32 << shift)) | (code << shift);
                self.bus.write_u32(reg_offset, updated);
            }
        }
        Ok(())
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        let bank_offset = (idx / 32) * 4;
        let bit = 1_u32 << (idx % 32);
        let reg_offset = match level {
            PinLevel::High => bcm_reg::GPSET0 + bank_offset,
            PinLevel::Low => bcm_reg::GPCLR0 + bank_offset,
        };
        self.bus.write_u32(reg_offset, bit);
        Ok(())
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        let idx = self.validate_pin(pin)?;
        let reg_offset = bcm_reg::GPLEV0 + (idx / 32) * 4;
        let bit = 1_u32 << (idx % 32);
        if (self.bus.read_u32(reg_offset) & bit) != 0 {
            Ok(PinLevel::High)
        } else {
            Ok(PinLevel::Low)
        }
    }
}

/// Hardware GPIO driver for Raspberry Pi 5 (`RP1` southbridge `IO_BANK0` + `RIO` + `PADS_BANK0`).
pub struct Rp1Gpio<B> {
    bus: B,
    max_pins: u8,
}

impl<B> Rp1Gpio<B> {
    /// Primary code-free constructor binding `bus` and `max_pins` (`28` for RP1 bank 0).
    #[must_use]
    pub const fn new(bus: B, max_pins: u8) -> Self {
        Self { bus, max_pins }
    }

    /// Secondary constructor for standard Raspberry Pi 5 RP1 GPIO Bank 0 (`28` pins).
    #[must_use]
    pub const fn pi5_bank0(bus: B) -> Self {
        Self::new(bus, 28)
    }

    /// Shared reference to the underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    fn validate_pin(&self, pin: GpioPin) -> Result<usize, GpioFault> {
        if pin.number() >= self.max_pins {
            return Err(GpioFault::PinOutOfRange {
                pin: pin.number(),
                max_pins: self.max_pins,
            });
        }
        Ok(usize::from(pin.number()))
    }
}

impl<B: RpiMmioBus> GpioController for Rp1Gpio<B> {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        let ctrl_offset = idx * rp1_reg::IO_PIN_STRIDE + rp1_reg::IO_CTRL_OFFSET;
        let current = self.bus.read_u32(ctrl_offset);
        let updated = (current & !0x1f_u32) | (func.rp1_funcsel() & 0x1f);
        self.bus.write_u32(ctrl_offset, updated);

        let bit = 1_u32 << idx;
        match func {
            PinFunction::Output => self.bus.write_u32(rp1_reg::RIO_OE_SET, bit),
            PinFunction::Input => self.bus.write_u32(rp1_reg::RIO_OE_CLR, bit),
            _ => {}
        }
        Ok(())
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        let pad_offset = rp1_reg::PADS_BASE + idx * 4;
        let cleared = self.bus.read_u32(pad_offset) & !(rp1_reg::PAD_PDE | rp1_reg::PAD_PUE);
        let bits = match pull {
            PinPull::None => 0,
            PinPull::PullDown => rp1_reg::PAD_PDE,
            PinPull::PullUp => rp1_reg::PAD_PUE,
        };
        self.bus.write_u32(pad_offset, cleared | bits);
        Ok(())
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        let idx = self.validate_pin(pin)?;
        let bit = 1_u32 << idx;
        match level {
            PinLevel::High => self.bus.write_u32(rp1_reg::RIO_OUT_SET, bit),
            PinLevel::Low => self.bus.write_u32(rp1_reg::RIO_OUT_CLR, bit),
        }
        Ok(())
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        let idx = self.validate_pin(pin)?;
        let bit = 1_u32 << idx;
        if (self.bus.read_u32(rp1_reg::RIO_IN) & bit) != 0 {
            Ok(PinLevel::High)
        } else {
            Ok(PinLevel::Low)
        }
    }
}

/// Capability-confining decorator restricting a [`GpioController`] strictly to pins in `allowed`.
pub struct PinScopedGpio<G> {
    origin: G,
    allowed: PinMask,
}

impl<G> PinScopedGpio<G> {
    /// Primary code-free constructor confining `origin` to `allowed` pins.
    #[must_use]
    pub const fn new(origin: G, allowed: PinMask) -> Self {
        Self { origin, allowed }
    }

    /// Granted [`PinMask`].
    #[must_use]
    pub const fn allowed(&self) -> PinMask {
        self.allowed
    }

    /// Shared reference to the decorated controller.
    #[must_use]
    pub const fn origin(&self) -> &G {
        &self.origin
    }

    fn guard(&self, pin: GpioPin) -> Result<(), GpioFault> {
        if self.allowed.permits(pin) {
            Ok(())
        } else {
            Err(GpioFault::PinNotAllowed(pin.number()))
        }
    }
}

impl<G: GpioController> GpioController for PinScopedGpio<G> {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        self.guard(pin)?;
        self.origin.set_function(pin, func)
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        self.guard(pin)?;
        self.origin.set_pull(pin, pull)
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        self.guard(pin)?;
        self.origin.write_level(pin, level)
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        self.guard(pin)?;
        self.origin.read_level(pin)
    }
}

/// Decorator permitting only `read_level` while denying all pin configuration and output writes.
pub struct ReadOnlyGpio<G> {
    origin: G,
}

impl<G> ReadOnlyGpio<G> {
    /// Primary code-free constructor wrapping `origin` in read-only mode.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }

    /// Underlying [`GpioController`].
    #[must_use]
    pub const fn origin(&self) -> &G {
        &self.origin
    }
}

impl<G: GpioController> GpioController for ReadOnlyGpio<G> {
    fn set_function(&mut self, _pin: GpioPin, _func: PinFunction) -> Result<(), GpioFault> {
        Err(GpioFault::WriteDenied)
    }

    fn set_pull(&mut self, _pin: GpioPin, _pull: PinPull) -> Result<(), GpioFault> {
        Err(GpioFault::WriteDenied)
    }

    fn write_level(&mut self, _pin: GpioPin, _level: PinLevel) -> Result<(), GpioFault> {
        Err(GpioFault::WriteDenied)
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        self.origin.read_level(pin)
    }
}

/// Telemetry decorator counting GPIO configuration, write, read, and denied operations.
pub struct CountedGpio<G> {
    origin: G,
    config_ops: u64,
    write_ops: u64,
    read_ops: Cell<u64>,
    denied_ops: Cell<u64>,
}

impl<G> CountedGpio<G> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: G) -> Self {
        Self {
            origin,
            config_ops: 0,
            write_ops: 0,
            read_ops: Cell::new(0),
            denied_ops: Cell::new(0),
        }
    }

    /// Number of successful `set_function` + `set_pull` calls.
    #[must_use]
    pub const fn config_ops(&self) -> u64 {
        self.config_ops
    }

    /// Number of successful `write_level` calls.
    #[must_use]
    pub const fn write_ops(&self) -> u64 {
        self.write_ops
    }

    /// Number of successful `read_level` calls.
    #[must_use]
    pub fn read_ops(&self) -> u64 {
        self.read_ops.get()
    }

    /// Number of failed/denied GPIO operations.
    #[must_use]
    pub fn denied_ops(&self) -> u64 {
        self.denied_ops.get()
    }

    /// Shared reference to the decorated controller.
    #[must_use]
    pub const fn origin(&self) -> &G {
        &self.origin
    }

    fn record_denied(&self) {
        self.denied_ops.set(self.denied_ops.get().saturating_add(1));
    }
}

impl<G: GpioController> GpioController for CountedGpio<G> {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        match self.origin.set_function(pin, func) {
            Ok(()) => {
                self.config_ops = self.config_ops.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.record_denied();
                Err(err)
            }
        }
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        match self.origin.set_pull(pin, pull) {
            Ok(()) => {
                self.config_ops = self.config_ops.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.record_denied();
                Err(err)
            }
        }
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        match self.origin.write_level(pin, level) {
            Ok(()) => {
                self.write_ops = self.write_ops.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.record_denied();
                Err(err)
            }
        }
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        match self.origin.read_level(pin) {
            Ok(level) => {
                self.read_ops.set(self.read_ops.get().saturating_add(1));
                Ok(level)
            }
            Err(err) => {
                self.record_denied();
                Err(err)
            }
        }
    }
}

/// Envelope composing [`CountedGpio`] around [`PinScopedGpio`] for least-privilege GPIO access.
pub struct SafeGpio<G> {
    inner: CountedGpio<PinScopedGpio<G>>,
}

impl<G> SafeGpio<G> {
    const fn from_inner(inner: CountedGpio<PinScopedGpio<G>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `origin` in pin-mask confinement + telemetry counting.
    #[must_use]
    pub const fn new(origin: G, allowed: PinMask) -> Self {
        Self::from_inner(CountedGpio::new(PinScopedGpio::new(origin, allowed)))
    }

    /// Telemetry counters for this confined GPIO handle.
    #[must_use]
    pub const fn metrics(&self) -> &CountedGpio<PinScopedGpio<G>> {
        &self.inner
    }
}

impl<G: GpioController> GpioController for SafeGpio<G> {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        self.inner.set_function(pin, func)
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        self.inner.set_pull(pin, pull)
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        self.inner.write_level(pin, level)
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        self.inner.read_level(pin)
    }
}

/// First-class deterministic fake [`GpioController`] shipped alongside the contract.
pub struct FkGpio {
    functions: [PinFunction; 58],
    pulls: [PinPull; 58],
    levels: [PinLevel; 58],
}

impl FkGpio {
    /// Primary code-free constructor initializing all 58 pins to `Input`, `None`, `Low`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            functions: [PinFunction::Input; 58],
            pulls: [PinPull::None; 58],
            levels: [PinLevel::Low; 58],
        }
    }

    /// Inspects the configured [`PinFunction`] of `pin`.
    #[must_use]
    pub const fn function_of(&self, pin: GpioPin) -> PinFunction {
        self.functions[pin.number() as usize]
    }

    /// Inspects the configured [`PinPull`] of `pin`.
    #[must_use]
    pub const fn pull_of(&self, pin: GpioPin) -> PinPull {
        self.pulls[pin.number() as usize]
    }
}

impl Default for FkGpio {
    fn default() -> Self {
        Self::new()
    }
}

impl GpioController for FkGpio {
    fn set_function(&mut self, pin: GpioPin, func: PinFunction) -> Result<(), GpioFault> {
        self.functions[usize::from(pin.number())] = func;
        Ok(())
    }

    fn set_pull(&mut self, pin: GpioPin, pull: PinPull) -> Result<(), GpioFault> {
        self.pulls[usize::from(pin.number())] = pull;
        Ok(())
    }

    fn write_level(&mut self, pin: GpioPin, level: PinLevel) -> Result<(), GpioFault> {
        self.levels[usize::from(pin.number())] = level;
        Ok(())
    }

    fn read_level(&self, pin: GpioPin) -> Result<PinLevel, GpioFault> {
        Ok(self.levels[usize::from(pin.number())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmio::FkMmioBus;

    #[test]
    fn pi4_bcm_gpio_programs_gpfsel_direct_pull_and_set_clear_registers() {
        let mut bus = FkMmioBus::<64>::new();
        // Seed GPLEV0 bit 14 high
        bus.seed(bcm_reg::GPLEV0, 1 << 14);
        let mut gpio = BcmGpio::pi4(bus);

        let pin14 = GpioPin::new(14).unwrap();
        let pin42 = GpioPin::new(42).unwrap();

        gpio.set_function(pin14, PinFunction::Alt0).unwrap();
        gpio.set_pull(pin14, PinPull::PullUp).unwrap();
        gpio.set_function(pin42, PinFunction::Output).unwrap();
        gpio.write_level(pin42, PinLevel::High).unwrap();

        // Pin 14 is in GPFSEL1 (offset 0x04), slot 4 => bits [14:12] = 0b100 (Alt0)
        assert_eq!((gpio.bus().inspect(0x04) >> 12) & 0b111, 0b100);
        // Pin 14 is in GPIO_PUP_PDN_CNTRL0 (offset 0xe4), slot 14 => bits [29:28] = 0b01 (PullUp)
        assert_eq!(
            (gpio.bus().inspect(bcm_reg::GPIO_PUP_PDN_CNTRL0) >> 28) & 0b11,
            0b01
        );
        // Pin 42 is in GPSET1 (offset 0x20), bit 10
        assert_eq!(gpio.bus().inspect(bcm_reg::GPSET0 + 4), 1 << 10);
        assert_eq!(gpio.read_level(pin14).unwrap(), PinLevel::High);
    }

    #[test]
    fn pi3_legacy_pull_and_pi5_rp1_gpio_program_correct_registers() {
        let mut pi3 = BcmGpio::pi3(FkMmioBus::<64>::new());
        let p15 = GpioPin::new(15).unwrap();
        pi3.set_pull(p15, PinPull::PullDown).unwrap();
        // Legacy sequence clears GPPUD and GPPUDCLK0 at the end
        assert_eq!(pi3.bus().inspect(bcm_reg::GPPUD), 0);
        assert_eq!(pi3.bus().inspect(bcm_reg::GPPUDCLK0), 0);
        assert_eq!(
            pi3.set_function(GpioPin::new(55).unwrap(), PinFunction::Input),
            Err(GpioFault::PinOutOfRange {
                pin: 55,
                max_pins: 54
            })
        );

        let mut rp1_bus = FkMmioBus::<256>::new();
        rp1_bus.seed(rp1_reg::RIO_IN, 1 << 4);
        let mut pi5 = Rp1Gpio::pi5_bank0(rp1_bus);
        let p4 = GpioPin::new(4).unwrap();
        pi5.set_function(p4, PinFunction::Output).unwrap();
        pi5.set_pull(p4, PinPull::PullUp).unwrap();
        pi5.write_level(p4, PinLevel::High).unwrap();

        assert_eq!(
            pi5.bus()
                .inspect(4 * rp1_reg::IO_PIN_STRIDE + rp1_reg::IO_CTRL_OFFSET)
                & 0x1f,
            rp1_reg::FUNCSEL_RIO
        );
        assert_eq!(pi5.bus().inspect(rp1_reg::RIO_OE_SET), 1 << 4);
        assert_eq!(pi5.bus().inspect(rp1_reg::RIO_OUT_SET), 1 << 4);
        assert_eq!(
            pi5.bus().inspect(rp1_reg::PADS_BASE + 4 * 4) & rp1_reg::PAD_PUE,
            rp1_reg::PAD_PUE
        );
        assert_eq!(pi5.read_level(p4).unwrap(), PinLevel::High);
    }

    #[test]
    fn safe_gpio_and_read_only_decorators_enforce_pin_capabilities_and_telemetry() {
        let p14 = GpioPin::new(14).unwrap();
        let p15 = GpioPin::new(15).unwrap();
        let p18 = GpioPin::new(18).unwrap();

        let mask = PinMask::single(p14).union(PinMask::single(p15));
        let mut safe = SafeGpio::new(FkGpio::new(), mask);

        safe.set_function(p14, PinFunction::Alt0).unwrap();
        safe.write_level(p15, PinLevel::High).unwrap();
        assert_eq!(safe.read_level(p15).unwrap(), PinLevel::High);
        assert_eq!(
            safe.write_level(p18, PinLevel::High),
            Err(GpioFault::PinNotAllowed(18))
        );

        assert_eq!(safe.metrics().config_ops(), 1);
        assert_eq!(safe.metrics().write_ops(), 1);
        assert_eq!(safe.metrics().read_ops(), 1);
        assert_eq!(safe.metrics().denied_ops(), 1);

        let mut ro = ReadOnlyGpio::new(safe);
        assert_eq!(ro.read_level(p15).unwrap(), PinLevel::High);
        assert_eq!(
            ro.write_level(p15, PinLevel::Low),
            Err(GpioFault::WriteDenied)
        );
    }
}
