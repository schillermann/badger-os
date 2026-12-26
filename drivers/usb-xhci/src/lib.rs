//! # `badger-usb-xhci`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap xHCI 1.0/1.1 USB host controller and
//! HID Boot Protocol keyboard & mouse driver for Badger OS (`R3`, `R10`, Plan 05):
//! - Architectural Capability, Operational, Runtime, Doorbell, PortSC & `USBLEGSUP` registers ([`regs`])
//! - Immutable 16-byte TRBs, USB standard/HID control setup packets, Boot HID descriptor parser,
//!   and zero-stack DMA [`InputContext`] writer ([`trb`])
//! - EN-US & DE-QWERTZ Boot Keyboard (`zero CapsLock`, `G5`) and relative Boot Mouse decoders ([`hid`])
//! - Pure polling [`XhciHidDriver`] over confined `MmioBus`, `badger-dma`-backed [`XhciDmaPool`],
//!   and `NanoClock` ([`controller`])

#![no_std]
#![forbid(unsafe_code)]

pub mod controller;
pub mod hid;
pub mod regs;
pub mod trb;

pub use controller::{XhciFault, XhciHidDriver, MAX_HID_ENDPOINTS, XHCI_DMA_PAGES};
pub use hid::{
    HidLayout, UsbHidEvent, UsbHidKeyboard, UsbHidMouse, HID_BOOT_KBD_REPORT_LEN,
    HID_BOOT_MOUSE_MIN_LEN,
};
pub use regs::{ContextSize, PortStatus, UsbSpeed, XhciCaps, XHCI_MMIO_SPAN};
pub use trb::{
    parse_hid_boot_interfaces, HidBootInterface, HidDeviceKind, InputContext, ParsedHidConfig,
    SetupTransferType, Trb, UsbSetupPacket, XhciDmaPool, XhciEvent, COMPLETION_SHORT_PACKET,
    COMPLETION_SUCCESS, MAX_CONFIG_HID_INTERFACES, TRB_BYTES,
};
