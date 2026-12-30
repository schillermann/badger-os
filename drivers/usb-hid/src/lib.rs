//! # `badger-usb-hid`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap USB 2.0 & HID 1.11 protocol building
//! blocks shared across host controller drivers (`badger-usb-xhci`, `badger-usb-dwc2`):
//! - Standard, HID, and Hub control setup packets ([`UsbSetupPacket`])
//! - USB Configuration / HID Interface descriptor parser ([`parse_hid_boot_interfaces`])
//! - Generic USB HID 1.11 Gamepad / Joystick Report Descriptor parser & decoder ([`gamepad`])

#![no_std]
#![forbid(unsafe_code)]

pub mod descriptor;
pub mod gamepad;

pub use descriptor::{
    parse_hid_boot_interfaces, HidBootInterface, HidDeviceKind, ParsedHidConfig, UsbSetupPacket,
    MAX_CONFIG_HID_INTERFACES,
};
pub use gamepad::{
    GamepadReportLayout, HidAxisField, HidButtonField, HidHatField, UsbHidGamepad,
    HID_GAMEPAD_MAX_REPORT_LEN,
};
