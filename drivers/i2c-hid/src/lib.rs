//! # `badger-i2c-hid`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DesignWare I²C polling master
//! and Microsoft HID-over-I²C 1.0 multi-touch touchscreen driver for Badger OS (`R3`, `R8`,
//! `R14`, `R15`):
//! - Narrow 3-method [`I2cBus`] contract, validated 7-bit [`I2cAddress`], and [`FakeI2cBus`]
//! - Synopsys DesignWare I²C polling master ([`DesignWareI2c`]) with Intel Haswell LPSS
//!   `D3hot -> D0` wake, `IC_SDA_HOLD` preservation, and `IC_CLR_TX_ABRT` NACK recovery
//! - Behavioral 30-byte [`I2cHidDescriptor`] building protocol wire commands directly
//! - Single-pass HID Digitizer Touch Screen (`0x0D/0x04`) report parser ([`TouchReportFormat`])
//! - Polling [`I2cHidTouch`] driver emitting [`TouchEvent::Tap`], [`TouchEvent::Move`], and
//!   [`TouchEvent::Release`] keyed by [`TouchId`]

#![no_std]
#![forbid(unsafe_code)]

pub mod descriptor;
pub mod designware;
pub mod i2c;
pub mod report;
pub mod touch;

pub use badger_compositor::TouchId;
pub use descriptor::{
    I2cHidDescriptor, I2C_HID_BCD_VERSION, I2C_HID_DESC_LEN, MAX_INPUT_FRAME_LEN,
    MAX_REPORT_DESC_LEN,
};
pub use designware::{
    DesignWareI2c, DESIGNWARE_COMP_TYPE, DESIGNWARE_MMIO_SPAN, LPSS_PMCSR_OFFSET,
};
pub use i2c::{FakeI2cBus, I2cAddress, I2cBus, I2cFault};
pub use report::{AxisRange, BitField, TouchContact, TouchReportFormat};
pub use touch::{I2cHidTouch, TouchDrain, TouchEvent, HID_DESC_REG_CANDIDATES};
