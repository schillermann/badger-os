//! # `badger-usb-xhci`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap xHCI 1.0/1.1 USB host controller and
//! HID keyboard, mouse, and gamepad driver for Badger OS (`R3`, `R10`, Plan 05):
//! - Architectural Capability, Operational, Runtime, Doorbell, PortSC & `USBLEGSUP` registers ([`regs`])
//! - Immutable 16-byte TRBs, USB standard/HID control setup packets, HID interface descriptor parser,
//!   and zero-stack DMA [`InputContext`] writer ([`trb`])
//! - EN-US & DE-QWERTZ Boot Keyboard (`zero CapsLock`, `G5`) and relative Boot Mouse decoders ([`hid`])
//! - Generic USB HID 1.11 Gamepad / Joystick Report Descriptor parser & decoder ([`gamepad`])
//! - Pure polling [`XhciHidDriver`] over confined `MmioBus`, `badger-dma`-backed [`XhciDmaPool`],
//!   and `NanoClock` ([`controller`])

#![no_std]
#![forbid(unsafe_code)]

pub mod controller;
pub use badger_usb_hid::gamepad;
pub mod hid;
pub mod regs;
pub mod trb;

pub use badger_usb_hid::{
    GamepadReportLayout, HidAxisField, HidButtonField, HidHatField, UsbHidGamepad,
    HID_GAMEPAD_MAX_REPORT_LEN,
};
pub use controller::{XhciFault, XhciHidDriver, MAX_HID_ENDPOINTS, XHCI_DMA_PAGES};
pub use hid::{
    HidLayout, UsbHidEvent, UsbHidKeyboard, UsbHidMouse, HID_BOOT_KBD_REPORT_LEN,
    HID_BOOT_MOUSE_MIN_LEN,
};
pub use regs::{ContextSize, PortStatus, UsbSpeed, XhciCaps, XHCI_MMIO_SPAN};
pub use trb::{
    parse_hid_boot_interfaces, parse_hub_interface, DeviceRoute, HidBootInterface, HidDeviceKind,
    HubInterface, InputContext, ParsedHidConfig, SetupTransferType, Trb, UsbSetupPacket,
    XhciDmaPool, XhciEvent, COMPLETION_SHORT_PACKET, COMPLETION_SUCCESS, MAX_CONFIG_HID_INTERFACES,
    TRB_BYTES,
};
