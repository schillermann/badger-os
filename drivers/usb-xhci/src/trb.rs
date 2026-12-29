//! Immutable xHCI 1.1 Transfer Request Blocks (TRBs), USB standard control setup packets,
//! USB HID Boot Interface descriptor parser, and zero-stack DMA [`InputContext`] writer
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

#![forbid(unsafe_code)]

use badger_dma::DmaAddress;
use badger_x86_64::BusFault;

use crate::regs::{ContextSize, UsbSpeed};

/// Byte length of every architectural xHCI TRB (`16` bytes).
pub const TRB_BYTES: usize = 16;
/// Maximum HID Boot Protocol endpoints discovered from a single USB configuration descriptor.
pub const MAX_CONFIG_HID_INTERFACES: usize = 4;

// --- TRB Type IDs (control[15:10]) ---
pub const TRB_TYPE_NORMAL: u8 = 1;
pub const TRB_TYPE_SETUP_STAGE: u8 = 2;
pub const TRB_TYPE_DATA_STAGE: u8 = 3;
pub const TRB_TYPE_STATUS_STAGE: u8 = 4;
pub const TRB_TYPE_LINK: u8 = 6;
pub const TRB_TYPE_ENABLE_SLOT: u8 = 9;
pub const TRB_TYPE_DISABLE_SLOT: u8 = 10;
pub const TRB_TYPE_ADDRESS_DEVICE: u8 = 11;
pub const TRB_TYPE_CONFIGURE_ENDPOINT: u8 = 12;
pub const TRB_TYPE_EVALUATE_CONTEXT: u8 = 13;
pub const TRB_TYPE_TRANSFER_EVENT: u8 = 32;
pub const TRB_TYPE_COMMAND_COMPLETION: u8 = 33;
pub const TRB_TYPE_PORT_STATUS_CHANGE: u8 = 34;

// --- TRB Completion Codes ---
pub const COMPLETION_SUCCESS: u8 = 1;
pub const COMPLETION_SHORT_PACKET: u8 = 13;

// --- TRB Control Bits ---
const TRB_CYCLE_BIT: u32 = 1 << 0;
const TRB_LINK_TOGGLE_CYCLE: u32 = 1 << 1;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR_IN: u32 = 1 << 16;

// --- USB Descriptor Types & HID Protocol Constants ---
const USB_DESC_CONFIGURATION: u8 = 0x02;
const USB_DESC_INTERFACE: u8 = 0x04;
const USB_DESC_ENDPOINT: u8 = 0x05;
const USB_DESC_HID: u8 = 0x21;
const USB_DESC_HID_REPORT: u8 = 0x22;
const USB_CLASS_HID: u8 = 0x03;
const USB_CLASS_HUB: u8 = 0x09;
const USB_SUBCLASS_NONE: u8 = 0x00;
const USB_SUBCLASS_BOOT: u8 = 0x01;
const USB_PROTO_NONE: u8 = 0x00;
const USB_PROTO_KEYBOARD: u8 = 0x01;
const USB_PROTO_MOUSE: u8 = 0x02;
const USB_EP_ATTR_INTERRUPT: u8 = 0x03;
const USB_EP_DIR_IN: u8 = 0x80;

/// Safe 4-method polymorphic contract exposing coherent 4 KiB physical RAM pages backed by
/// `badger-dma` physical addresses (`R3`, dyn-compatible).
pub trait XhciDmaPool {
    /// Physical DMA address of 4 KiB page `page`.
    fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault>;

    /// Reads `dst.len()` coherent bytes from `(page, offset)` with memory ordering.
    fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault>;

    /// Writes `src` bytes into `(page, offset)` with memory ordering before doorbell rings.
    fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault>;

    /// Zeroes an entire 4 KiB page before handing it to xHCI hardware.
    fn zero_page(&mut self, page: usize) -> Result<(), BusFault>;
}

/// Transfer Type encoded in `SetupStage` TRB (`control[17:16]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupTransferType {
    NoData = 0,
    InData = 3,
}

/// Immutable 16-byte xHCI Transfer Request Block (`param`, `status`, `control`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trb {
    param: u64,
    status: u32,
    control: u32,
}

impl Trb {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(param: u64, status: u32, control: u32) -> Self {
        Self {
            param,
            status,
            control,
        }
    }

    /// Decodes a little-endian 16-byte TRB read from DMA ring memory.
    #[must_use]
    pub const fn from_bytes(raw: [u8; TRB_BYTES]) -> Self {
        let param = u64::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]);
        let status = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]);
        let control = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        Self::new(param, status, control)
    }

    /// Encodes this TRB into little-endian 16-byte DMA wire format.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; TRB_BYTES] {
        let p = self.param.to_le_bytes();
        let s = self.status.to_le_bytes();
        let c = self.control.to_le_bytes();
        [
            p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], s[0], s[1], s[2], s[3], c[0], c[1],
            c[2], c[3],
        ]
    }

    /// Returns `true` if the TRB's Cycle bit matches `expected_cycle`.
    #[must_use]
    pub const fn matches_cycle(self, expected_cycle: bool) -> bool {
        ((self.control & TRB_CYCLE_BIT) != 0) == expected_cycle
    }

    /// TRB Type field (`control[15:10]`).
    #[must_use]
    pub const fn trb_type(self) -> u8 {
        ((self.control >> 10) & 0x3F) as u8
    }

    /// Decodes an Event Ring TRB into a typed [`XhciEvent`].
    #[must_use]
    pub const fn decode_event(self) -> XhciEvent {
        let completion_code = ((self.status >> 24) & 0xFF) as u8;
        let slot_id = ((self.control >> 24) & 0xFF) as u8;
        match self.trb_type() {
            TRB_TYPE_COMMAND_COMPLETION => XhciEvent::CommandCompletion {
                slot_id,
                completion_code,
                cmd_trb_phys: self.param,
            },
            TRB_TYPE_TRANSFER_EVENT => XhciEvent::TransferEvent {
                slot_id,
                endpoint_id: ((self.control >> 16) & 0x1F) as u8,
                completion_code,
                residual: self.status & 0x00FF_FFFF,
            },
            TRB_TYPE_PORT_STATUS_CHANGE => XhciEvent::PortStatusChange {
                port_id: ((self.param >> 24) & 0xFF) as u8,
            },
            other => XhciEvent::Other(other),
        }
    }

    const fn control_word(trb_type: u8, flags: u32, cycle: bool) -> u32 {
        ((trb_type as u32) << 10) | flags | if cycle { TRB_CYCLE_BIT } else { 0 }
    }

    /// Builds an `Enable Slot` Command TRB.
    #[must_use]
    pub const fn enable_slot(cycle: bool) -> Self {
        Self::new(0, 0, Self::control_word(TRB_TYPE_ENABLE_SLOT, 0, cycle))
    }

    /// Builds a `Disable Slot` Command TRB for `slot_id`.
    #[must_use]
    pub const fn disable_slot(slot_id: u8, cycle: bool) -> Self {
        let flags = (slot_id as u32) << 24;
        Self::new(
            0,
            0,
            Self::control_word(TRB_TYPE_DISABLE_SLOT, flags, cycle),
        )
    }

    /// Builds an `Address Device` Command TRB pointing to `input_ctx_phys`.
    #[must_use]
    pub const fn address_device(input_ctx_phys: u64, slot_id: u8, cycle: bool) -> Self {
        let flags = (slot_id as u32) << 24;
        Self::new(
            input_ctx_phys,
            0,
            Self::control_word(TRB_TYPE_ADDRESS_DEVICE, flags, cycle),
        )
    }

    /// Builds a `Configure Endpoint` Command TRB pointing to `input_ctx_phys`.
    #[must_use]
    pub const fn configure_endpoint(input_ctx_phys: u64, slot_id: u8, cycle: bool) -> Self {
        let flags = (slot_id as u32) << 24;
        Self::new(
            input_ctx_phys,
            0,
            Self::control_word(TRB_TYPE_CONFIGURE_ENDPOINT, flags, cycle),
        )
    }

    /// Builds an `Evaluate Context` Command TRB updating EP0 max packet size.
    #[must_use]
    pub const fn evaluate_context(input_ctx_phys: u64, slot_id: u8, cycle: bool) -> Self {
        let flags = (slot_id as u32) << 24;
        Self::new(
            input_ctx_phys,
            0,
            Self::control_word(TRB_TYPE_EVALUATE_CONTEXT, flags, cycle),
        )
    }

    /// Builds a `Setup Stage` TRB embedding an 8-byte USB control [`UsbSetupPacket`].
    #[must_use]
    pub const fn setup_stage(setup: UsbSetupPacket, trt: SetupTransferType, cycle: bool) -> Self {
        let flags = TRB_IDT | ((trt as u32) << 16);
        Self::new(
            setup.as_u64_le(),
            8,
            Self::control_word(TRB_TYPE_SETUP_STAGE, flags, cycle),
        )
    }

    /// Builds an IN `Data Stage` TRB writing up to `len` bytes into `buf_phys`.
    #[must_use]
    pub const fn data_stage_in(buf_phys: u64, len: u16, cycle: bool) -> Self {
        Self::new(
            buf_phys,
            len as u32,
            Self::control_word(TRB_TYPE_DATA_STAGE, TRB_DIR_IN, cycle),
        )
    }

    /// Builds an IN `Status Stage` TRB (`IOC=1`, `DIR=IN`) terminating a No-Data control request.
    #[must_use]
    pub const fn status_stage_in(cycle: bool) -> Self {
        Self::new(
            0,
            0,
            Self::control_word(TRB_TYPE_STATUS_STAGE, TRB_IOC | TRB_DIR_IN, cycle),
        )
    }

    /// Builds an OUT `Status Stage` TRB (`IOC=1`, `DIR=OUT`) terminating an IN-Data control request.
    #[must_use]
    pub const fn status_stage_out(cycle: bool) -> Self {
        Self::new(
            0,
            0,
            Self::control_word(TRB_TYPE_STATUS_STAGE, TRB_IOC, cycle),
        )
    }

    /// Builds a `Normal` Interrupt-IN Transfer TRB with both `IOC` and `ISP` set so short HID
    /// reports (e.g. 3/4-byte boot mice into an 8-byte buffer) always complete immediately.
    #[must_use]
    pub const fn normal_in(buf_phys: u64, len: u16, cycle: bool) -> Self {
        Self::new(
            buf_phys,
            len as u32,
            Self::control_word(TRB_TYPE_NORMAL, TRB_IOC | TRB_ISP, cycle),
        )
    }

    /// Builds a `Link` TRB wrapping a ring back to `target_phys` with `Toggle Cycle` enabled.
    #[must_use]
    pub const fn link_toggle_cycle(target_phys: u64, cycle: bool) -> Self {
        Self::new(
            target_phys,
            0,
            Self::control_word(TRB_TYPE_LINK, TRB_LINK_TOGGLE_CYCLE, cycle),
        )
    }
}

/// Decoded xHCI Event Ring notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XhciEvent {
    CommandCompletion {
        slot_id: u8,
        completion_code: u8,
        cmd_trb_phys: u64,
    },
    TransferEvent {
        slot_id: u8,
        endpoint_id: u8,
        completion_code: u8,
        residual: u32,
    },
    PortStatusChange {
        port_id: u8,
    },
    Other(u8),
}

/// Immutable 8-byte USB Standard / Class Control Setup Packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsbSetupPacket {
    bytes: [u8; 8],
}

impl UsbSetupPacket {
    /// Code-free primary constructor encoding the 5 standard USB setup fields.
    #[must_use]
    pub const fn new(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> Self {
        let v = value.to_le_bytes();
        let i = index.to_le_bytes();
        let l = length.to_le_bytes();
        Self {
            bytes: [request_type, request, v[0], v[1], i[0], i[1], l[0], l[1]],
        }
    }

    /// `GET_DESCRIPTOR(Device)` reading `len` bytes (`8` or `18`).
    #[must_use]
    pub const fn get_device_descriptor(len: u16) -> Self {
        Self::new(0x80, 0x06, 0x0100, 0, len)
    }

    /// `GET_DESCRIPTOR(Configuration, 0)` reading `len` bytes.
    #[must_use]
    pub const fn get_config_descriptor(len: u16) -> Self {
        Self::new(0x80, 0x06, 0x0200, 0, len)
    }

    /// `SET_CONFIGURATION(config_value)`.
    #[must_use]
    pub const fn set_configuration(config_value: u8) -> Self {
        Self::new(0x00, 0x09, config_value as u16, 0, 0)
    }

    /// HID class `SET_PROTOCOL(Boot = 0)` for `interface`.
    #[must_use]
    pub const fn set_protocol_boot(interface: u8) -> Self {
        Self::new(0x21, 0x0B, 0, interface as u16, 0)
    }

    /// HID class `SET_IDLE(duration = 0, report_id = 0)` for `interface`.
    #[must_use]
    pub const fn set_idle_zero(interface: u8) -> Self {
        Self::new(0x21, 0x0A, 0, interface as u16, 0)
    }

    /// Standard/HID `GET_DESCRIPTOR(HID Report = 0x22)` for `interface` reading `len` bytes.
    #[must_use]
    pub const fn get_hid_report_descriptor(interface: u8, len: u16) -> Self {
        Self::new(0x81, 0x06, 0x2200, interface as u16, len)
    }

    /// USB 2.0 Hub class `GET_DESCRIPTOR(Hub = 0x29)` reading `len` bytes (`9` for header).
    #[must_use]
    pub const fn get_hub_descriptor(len: u16) -> Self {
        Self::new(0xA0, 0x06, 0x2900, 0, len)
    }

    /// USB 2.0 Hub class `SET_FEATURE(feature)` targeting 1-based downstream `port`.
    #[must_use]
    pub const fn set_hub_port_feature(port: u8, feature: u16) -> Self {
        Self::new(0x23, 0x03, feature, port as u16, 0)
    }

    /// USB 2.0 Hub class `CLEAR_FEATURE(feature)` targeting 1-based downstream `port`.
    #[must_use]
    pub const fn clear_hub_port_feature(port: u8, feature: u16) -> Self {
        Self::new(0x23, 0x01, feature, port as u16, 0)
    }

    /// USB 2.0 Hub class `GET_PORT_STATUS` reading 4 bytes (`wPortStatus`, `wPortChange`).
    #[must_use]
    pub const fn get_hub_port_status(port: u8) -> Self {
        Self::new(0xA3, 0x00, 0, port as u16, 4)
    }

    /// Little-endian 64-bit representation embedded directly in `SetupStage.param`.
    #[must_use]
    pub const fn as_u64_le(self) -> u64 {
        u64::from_le_bytes(self.bytes)
    }
}

/// Supported USB HID 1.11 device kinds (Boot Keyboard/Mouse + Non-Boot HID Gamepad).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidDeviceKind {
    Keyboard,
    Mouse,
    Gamepad,
}

/// Immutable parsed USB HID interface + Interrupt-IN endpoint descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidBootInterface {
    kind: HidDeviceKind,
    interface_number: u8,
    endpoint_num: u8,
    max_packet_size: u16,
    interval: u8,
    report_desc_len: u16,
}

impl HidBootInterface {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        kind: HidDeviceKind,
        interface_number: u8,
        endpoint_num: u8,
        max_packet_size: u16,
        interval: u8,
    ) -> Self {
        Self {
            kind,
            interface_number,
            endpoint_num,
            max_packet_size,
            interval,
            report_desc_len: 0,
        }
    }

    /// Returns a copy carrying the HID Report Descriptor byte length (`wDescriptorLength`).
    #[must_use]
    pub const fn with_report_desc_len(mut self, report_desc_len: u16) -> Self {
        self.report_desc_len = report_desc_len;
        self
    }

    /// Boot keyboard, boot mouse, or non-boot HID gamepad classification.
    #[must_use]
    pub const fn kind(self) -> HidDeviceKind {
        self.kind
    }

    /// USB interface number (`bInterfaceNumber`).
    #[must_use]
    pub const fn interface_number(self) -> u8 {
        self.interface_number
    }

    /// USB endpoint number (`1..=15`) for the Interrupt-IN endpoint.
    #[must_use]
    pub const fn endpoint_num(self) -> u8 {
        self.endpoint_num
    }

    /// xHCI Device Context Index (`DCI = 2 * endpoint_num + 1` for IN endpoints).
    #[must_use]
    pub const fn dci(self) -> u8 {
        self.endpoint_num.saturating_mul(2).saturating_add(1)
    }

    /// Endpoint `wMaxPacketSize`.
    #[must_use]
    pub const fn max_packet_size(self) -> u16 {
        self.max_packet_size
    }

    /// Raw USB `bInterval` field.
    #[must_use]
    pub const fn interval(self) -> u8 {
        self.interval
    }

    /// HID Report Descriptor byte length (`wDescriptorLength`, or `0` if absent).
    #[must_use]
    pub const fn report_desc_len(self) -> u16 {
        self.report_desc_len
    }
}

/// Immutable result of parsing a USB Configuration Descriptor for Boot HID interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedHidConfig {
    config_value: u8,
    interfaces: [Option<HidBootInterface>; MAX_CONFIG_HID_INTERFACES],
    count: usize,
}

impl ParsedHidConfig {
    /// `bConfigurationValue` from the Configuration Descriptor (`0` if invalid/absent).
    #[must_use]
    pub const fn config_value(&self) -> u8 {
        self.config_value
    }

    /// Number of discovered Boot HID interfaces (`0..=4`).
    #[must_use]
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Returns the `index`-th discovered [`HidBootInterface`].
    #[must_use]
    pub const fn get(&self, index: usize) -> Option<HidBootInterface> {
        if index < self.count {
            self.interfaces[index]
        } else {
            None
        }
    }
}

/// Parses a raw USB Configuration Descriptor blob, extracting `bConfigurationValue` and every
/// default-setting (`bAlternateSetting == 0`) HID Boot Protocol Keyboard (`03/01/01`), Mouse
/// (`03/01/02`), or Non-Boot HID Gamepad candidate (`03/00/00`) interface with its Interrupt-IN
/// endpoint and HID Report Descriptor length.
#[must_use]
pub fn parse_hid_boot_interfaces(buf: &[u8]) -> ParsedHidConfig {
    let mut config_value = 0u8;
    let mut interfaces = [None; MAX_CONFIG_HID_INTERFACES];
    let mut count = 0usize;

    let mut active_hid: Option<(HidDeviceKind, u8, u16)> = None;
    let mut offset = 0usize;

    while offset + 2 <= buf.len() {
        let len = buf[offset] as usize;
        let desc_type = buf[offset + 1];
        if len < 2 || offset + len > buf.len() {
            break;
        }
        let slice = &buf[offset..offset + len];
        match desc_type {
            USB_DESC_CONFIGURATION if len >= 9 && config_value == 0 => {
                config_value = slice[5];
            }
            USB_DESC_INTERFACE if len >= 9 => {
                let if_num = slice[2];
                let alt_setting = slice[3];
                let class = slice[5];
                let subclass = slice[6];
                let proto = slice[7];
                active_hid = if alt_setting == 0 && class == USB_CLASS_HID {
                    match (subclass, proto) {
                        (USB_SUBCLASS_BOOT, USB_PROTO_KEYBOARD) => {
                            Some((HidDeviceKind::Keyboard, if_num, 0))
                        }
                        (USB_SUBCLASS_BOOT, USB_PROTO_MOUSE) => {
                            Some((HidDeviceKind::Mouse, if_num, 0))
                        }
                        (USB_SUBCLASS_NONE, USB_PROTO_NONE) => {
                            Some((HidDeviceKind::Gamepad, if_num, 0))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
            }
            USB_DESC_HID if len >= 9 => {
                if let Some((kind, if_num, _)) = active_hid {
                    if slice[6] == USB_DESC_HID_REPORT {
                        let report_len = u16::from_le_bytes([slice[7], slice[8]]);
                        active_hid = Some((kind, if_num, report_len));
                    }
                }
            }
            USB_DESC_ENDPOINT if len >= 7 => {
                if let Some((kind, if_num, report_desc_len)) = active_hid {
                    let ep_addr = slice[2];
                    let attrs = slice[3];
                    let mps = u16::from_le_bytes([slice[4], slice[5]]) & 0x07FF;
                    let interval = slice[6];
                    let is_intr_in =
                        (ep_addr & USB_EP_DIR_IN) != 0 && (attrs & 0x03) == USB_EP_ATTR_INTERRUPT;
                    let ep_num = ep_addr & 0x0F;
                    if is_intr_in && ep_num > 0 && mps > 0 && count < MAX_CONFIG_HID_INTERFACES {
                        interfaces[count] = Some(
                            HidBootInterface::new(kind, if_num, ep_num, mps, interval)
                                .with_report_desc_len(report_desc_len),
                        );
                        count += 1;
                        active_hid = None;
                    }
                }
            }
            _ => {}
        }
        offset += len;
    }

    ParsedHidConfig {
        config_value,
        interfaces,
        count,
    }
}

/// Immutable USB topology route for xHCI Slot Context (`Root Hub Port`, `Route String`,
/// and High-Speed Split Transaction Translator `Parent Hub Slot` / `Parent Port`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRoute {
    root_port: u8,
    route_string: u32,
    parent_hub_slot: u8,
    parent_port: u8,
}

impl DeviceRoute {
    /// Route for a device attached directly to a root-hub port.
    #[must_use]
    pub const fn root(root_port: u8) -> Self {
        Self {
            root_port,
            route_string: 0,
            parent_hub_slot: 0,
            parent_port: 0,
        }
    }

    /// Route for a device attached to 1-based `hub_port` of a root-connected USB 2.0 hub.
    ///
    /// When `needs_tt` is `true` (Low/Full-Speed device behind a High-Speed hub), populates the
    /// xHCI Split Transaction Translator `parent_hub_slot` and `parent_port` fields.
    #[must_use]
    pub const fn behind_hub(root_port: u8, hub_slot_id: u8, hub_port: u8, needs_tt: bool) -> Self {
        Self {
            root_port,
            route_string: (hub_port & 0x0F) as u32,
            parent_hub_slot: if needs_tt { hub_slot_id } else { 0 },
            parent_port: if needs_tt { hub_port } else { 0 },
        }
    }

    /// 1-based Root Hub Port Number (`SlotContext.DW1[23:16]`).
    #[must_use]
    pub const fn root_port(self) -> u8 {
        self.root_port
    }

    /// 20-bit xHCI Route String (`SlotContext.DW0[19:0]`).
    #[must_use]
    pub const fn route_string(self) -> u32 {
        self.route_string
    }

    /// Parent High-Speed Hub Slot ID (`SlotContext.DW2[7:0]`, `0` if no TT needed).
    #[must_use]
    pub const fn parent_hub_slot(self) -> u8 {
        self.parent_hub_slot
    }

    /// 1-based Parent Hub Port Number (`SlotContext.DW2[15:8]`, `0` if no TT needed).
    #[must_use]
    pub const fn parent_port(self) -> u8 {
        self.parent_port
    }
}

/// Immutable parsed USB 2.0 Hub interface + Interrupt-IN Status Change endpoint descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubInterface {
    config_value: u8,
    endpoint_num: u8,
    max_packet_size: u16,
    interval: u8,
}

impl HubInterface {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        config_value: u8,
        endpoint_num: u8,
        max_packet_size: u16,
        interval: u8,
    ) -> Self {
        Self {
            config_value,
            endpoint_num,
            max_packet_size,
            interval,
        }
    }

    /// `bConfigurationValue` to activate via `SET_CONFIGURATION`.
    #[must_use]
    pub const fn config_value(self) -> u8 {
        self.config_value
    }

    /// xHCI Device Context Index (`DCI = 2 * endpoint_num + 1`) for the Status Change endpoint.
    #[must_use]
    pub const fn dci(self) -> u8 {
        self.endpoint_num.saturating_mul(2).saturating_add(1)
    }

    /// Status Change endpoint `wMaxPacketSize`.
    #[must_use]
    pub const fn max_packet_size(self) -> u16 {
        self.max_packet_size
    }

    /// Raw USB `bInterval` field.
    #[must_use]
    pub const fn interval(self) -> u8 {
        self.interval
    }
}

/// Parses a raw USB Configuration Descriptor blob for a default-setting (`bAlternateSetting == 0`)
/// USB Hub (`bInterfaceClass == 0x09`) interface and its Interrupt-IN Status Change endpoint.
#[must_use]
pub fn parse_hub_interface(buf: &[u8]) -> Option<HubInterface> {
    let mut config_value = 0u8;
    let mut in_hub_iface = false;
    let mut offset = 0usize;

    while offset + 2 <= buf.len() {
        let len = buf[offset] as usize;
        let desc_type = buf[offset + 1];
        if len < 2 || offset + len > buf.len() {
            break;
        }
        let slice = &buf[offset..offset + len];
        match desc_type {
            USB_DESC_CONFIGURATION if len >= 9 && config_value == 0 => {
                config_value = slice[5];
            }
            USB_DESC_INTERFACE if len >= 9 => {
                let alt_setting = slice[3];
                let class = slice[5];
                let subclass = slice[6];
                in_hub_iface =
                    alt_setting == 0 && class == USB_CLASS_HUB && subclass == USB_SUBCLASS_NONE;
            }
            USB_DESC_ENDPOINT if len >= 7 && in_hub_iface => {
                let ep_addr = slice[2];
                let attrs = slice[3];
                let mps = u16::from_le_bytes([slice[4], slice[5]]) & 0x07FF;
                let interval = slice[6];
                let is_intr_in =
                    (ep_addr & USB_EP_DIR_IN) != 0 && (attrs & 0x03) == USB_EP_ATTR_INTERRUPT;
                let ep_num = ep_addr & 0x0F;
                if is_intr_in && ep_num > 0 && mps > 0 && config_value != 0 {
                    return Some(HubInterface::new(config_value, ep_num, mps, interval));
                }
            }
            _ => {}
        }
        offset += len;
    }

    None
}

/// Zero-stack xHCI Input Context writer operating directly on a dedicated 4 KiB DMA page
/// (`R15` — zero 2 KiB stack buffers), honoring both `Bytes32` (`CSZ=0`) and `Bytes64` (`CSZ=1`).
#[derive(Clone, Copy, Debug)]
pub struct InputContext {
    page: usize,
    stride: ContextSize,
}

impl InputContext {
    /// Code-free primary constructor binding the target DMA `page` and hardware `stride`.
    #[must_use]
    pub const fn new(page: usize, stride: ContextSize) -> Self {
        Self { page, stride }
    }

    /// Zeroes the staging DMA page before populating Input Control, Slot, and Endpoint Contexts.
    pub fn clear<P: XhciDmaPool>(&self, dma: &mut P) -> Result<(), BusFault> {
        dma.zero_page(self.page)
    }

    /// Physical DMA address of this Input Context (`offset 0` of `self.page`).
    pub fn phys_addr<P: XhciDmaPool>(&self, dma: &P) -> Result<u64, BusFault> {
        Ok(dma.page_phys(self.page)?.raw())
    }

    fn write_dw<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        ctx_index: usize,
        dw_index: usize,
        value: u32,
    ) -> Result<(), BusFault> {
        let off = ctx_index * self.stride.bytes() + dw_index * 4;
        dma.write_bytes(self.page, off, &value.to_le_bytes())
    }

    /// Sets Input Control Context `Add Context Flags` (DW1).
    pub fn set_add_flags<P: XhciDmaPool>(&self, dma: &mut P, flags: u32) -> Result<(), BusFault> {
        self.write_dw(dma, 0, 1, flags)
    }

    /// Populates Slot Context (index 1) for a root-hub port and highest valid `context_entries` DCI.
    pub fn write_slot_context<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        root_port: u8,
        speed: UsbSpeed,
        context_entries: u8,
    ) -> Result<(), BusFault> {
        self.write_slot_context_for_route(dma, DeviceRoute::root(root_port), speed, context_entries)
    }

    /// Populates Slot Context (index 1) for a root- or hub-attached device [`DeviceRoute`].
    pub fn write_slot_context_for_route<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        route: DeviceRoute,
        speed: UsbSpeed,
        context_entries: u8,
    ) -> Result<(), BusFault> {
        let dw0 = (route.route_string() & 0x000F_FFFF)
            | (u32::from(speed.raw_id()) << 20)
            | (u32::from(context_entries) << 27);
        let dw1 = u32::from(route.root_port()) << 16;
        let dw2 = u32::from(route.parent_hub_slot()) | (u32::from(route.parent_port()) << 8);
        self.write_dw(dma, 1, 0, dw0)?;
        self.write_dw(dma, 1, 1, dw1)?;
        self.write_dw(dma, 1, 2, dw2)
    }

    /// Populates Slot Context (index 1) for an active root-attached USB 2.0 Hub (`Hub = 1`,
    /// `Number of Ports`, and High-Speed `TTT`).
    pub fn write_hub_slot_context<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        root_port: u8,
        speed: UsbSpeed,
        context_entries: u8,
        num_ports: u8,
        ttt: u8,
    ) -> Result<(), BusFault> {
        let dw0 =
            (u32::from(speed.raw_id()) << 20) | (1u32 << 26) | (u32::from(context_entries) << 27);
        let dw1 = (u32::from(root_port) << 16) | (u32::from(num_ports) << 24);
        let dw2 = if speed == UsbSpeed::High {
            u32::from(ttt & 0x03) << 16
        } else {
            0
        };
        self.write_dw(dma, 1, 0, dw0)?;
        self.write_dw(dma, 1, 1, dw1)?;
        self.write_dw(dma, 1, 2, dw2)
    }

    /// Populates Control EP0 Context (index 2, DCI = 1).
    pub fn write_ep0_context<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        max_packet_size: u16,
        tr_ring_phys: u64,
    ) -> Result<(), BusFault> {
        // CErr = 3, EPType = 4 (Control Bidirectional), MaxPacketSize in [31:16].
        let dw1 = (3u32 << 1) | (4u32 << 3) | (u32::from(max_packet_size) << 16);
        let tr_ptr = (tr_ring_phys & !0xF) | 1; // DCS = 1
        self.write_dw(dma, 2, 1, dw1)?;
        self.write_dw(dma, 2, 2, tr_ptr as u32)?;
        self.write_dw(dma, 2, 3, (tr_ptr >> 32) as u32)?;
        self.write_dw(dma, 2, 4, 8)
    }

    /// Populates an Interrupt-IN Endpoint Context at `ctx_index = 1 + dci`.
    pub fn write_interrupt_in_context<P: XhciDmaPool>(
        &self,
        dma: &mut P,
        dci: u8,
        speed: UsbSpeed,
        max_packet_size: u16,
        b_interval: u8,
        tr_ring_phys: u64,
    ) -> Result<(), BusFault> {
        let ctx_index = 1 + (dci as usize);
        if ctx_index >= 33 {
            return Err(BusFault::OutOfRange);
        }
        let interval = speed.xhci_interrupt_interval(b_interval);
        let dw0 = u32::from(interval) << 16;
        // CErr = 3, EPType = 7 (Interrupt IN), MaxPacketSize in [31:16].
        let dw1 = (3u32 << 1) | (7u32 << 3) | (u32::from(max_packet_size) << 16);
        let tr_ptr = (tr_ring_phys & !0xF) | 1; // DCS = 1
        let dw4 = 8u32 | (u32::from(max_packet_size) << 16); // AvgTRB=8, MaxESITPayloadLo=MPS
        self.write_dw(dma, ctx_index, 0, dw0)?;
        self.write_dw(dma, ctx_index, 1, dw1)?;
        self.write_dw(dma, ctx_index, 2, tr_ptr as u32)?;
        self.write_dw(dma, ctx_index, 3, (tr_ptr >> 32) as u32)?;
        self.write_dw(dma, ctx_index, 4, dw4)
    }
}

#[cfg(test)]
mod tests {
    use badger_dma::PAGE_SIZE;

    use super::*;

    struct SinglePageDma {
        bytes: [u8; PAGE_SIZE],
    }

    impl SinglePageDma {
        fn new() -> Self {
            Self {
                bytes: [0; PAGE_SIZE],
            }
        }
    }

    impl XhciDmaPool for SinglePageDma {
        fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
            if page != 0 {
                return Err(BusFault::OutOfRange);
            }
            Ok(DmaAddress::new(0x0100_0000))
        }

        fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
            if page != 0 || offset + dst.len() > PAGE_SIZE {
                return Err(BusFault::OutOfRange);
            }
            dst.copy_from_slice(&self.bytes[offset..offset + dst.len()]);
            Ok(())
        }

        fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
            if page != 0 || offset + src.len() > PAGE_SIZE {
                return Err(BusFault::OutOfRange);
            }
            self.bytes[offset..offset + src.len()].copy_from_slice(src);
            Ok(())
        }

        fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
            if page != 0 {
                return Err(BusFault::OutOfRange);
            }
            self.bytes.fill(0);
            Ok(())
        }
    }

    #[test]
    fn parses_composite_keyboard_and_mouse_and_skips_nonzero_alt_settings() {
        // Synthetic USB Configuration Descriptor with Interface 0 (Boot Keyboard, alt=0),
        // Interface 0 alt=1 duplicate (must be ignored), and Interface 1 (Boot Mouse, alt=0).
        let desc: [u8; 75] = [
            // Configuration descriptor (9 bytes): bConfigurationValue = 1
            9, 0x02, 75, 0, 2, 1, 0, 0xA0, 50,
            // Interface 0, alt 0: HID Boot Keyboard (03/01/01)
            9, 0x04, 0, 0, 1, 0x03, 0x01, 0x01, 0, // HID descriptor (9 bytes, skipped)
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 63, 0,
            // Endpoint 0x81: Interrupt IN, MPS=8, bInterval=10
            7, 0x05, 0x81, 0x03, 8, 0, 10, // Interface 0, alt 1 (must be skipped!)
            9, 0x04, 0, 1, 1, 0x03, 0x01, 0x01, 0, 7, 0x05, 0x83, 0x03, 8, 0, 10,
            // Interface 1, alt 0: HID Boot Mouse (03/01/02)
            9, 0x04, 1, 0, 1, 0x03, 0x01, 0x02, 0, // HID descriptor (9 bytes)
            9, 0x21, 0x11, 0x01, 0, 1, 0x22, 52, 0,
            // Endpoint 0x82: Interrupt IN, MPS=8, bInterval=8
            7, 0x05, 0x82, 0x03, 8, 0, 8,
        ];

        let parsed = parse_hid_boot_interfaces(&desc);
        assert_eq!(parsed.config_value(), 1);
        assert_eq!(parsed.count(), 2);

        let kbd = parsed.get(0).unwrap();
        assert_eq!(kbd.kind(), HidDeviceKind::Keyboard);
        assert_eq!(kbd.interface_number(), 0);
        assert_eq!(kbd.endpoint_num(), 1);
        assert_eq!(kbd.dci(), 3);
        assert_eq!(kbd.max_packet_size(), 8);

        let mouse = parsed.get(1).unwrap();
        assert_eq!(mouse.kind(), HidDeviceKind::Mouse);
        assert_eq!(mouse.interface_number(), 1);
        assert_eq!(mouse.endpoint_num(), 2);
        assert_eq!(mouse.dci(), 5);
    }

    #[test]
    fn config_descriptor_parser_discovers_non_boot_hid_gamepad_and_report_len() {
        // Exact 41-byte Configuration Descriptor from Hama / DragonRise 0079:0006 gamepad.
        let desc: [u8; 41] = [
            // Configuration: wTotalLength=41, bNumInterfaces=1, bConfigurationValue=1
            9, 0x02, 41, 0, 1, 1, 0, 0x80, 250,
            // Interface 0, alt 0: Non-Boot HID (03/00/00), 2 endpoints (IN + OUT)
            9, 0x04, 0, 0, 2, 0x03, 0x00, 0x00, 0,
            // HID descriptor: bcdHID=1.10, Report Descriptor (0x22), wDescriptorLength=101
            9, 0x21, 0x10, 0x01, 33, 1, 0x22, 101, 0,
            // Endpoint 0x81: Interrupt IN, MPS=8, bInterval=10
            7, 0x05, 0x81, 0x03, 8, 0, 10, // Endpoint 0x01: Interrupt OUT (ignored)
            7, 0x05, 0x01, 0x03, 8, 0, 10,
        ];

        let parsed = parse_hid_boot_interfaces(&desc);
        assert_eq!(parsed.config_value(), 1);
        assert_eq!(parsed.count(), 1);

        let pad = parsed.get(0).unwrap();
        assert_eq!(pad.kind(), HidDeviceKind::Gamepad);
        assert_eq!(pad.interface_number(), 0);
        assert_eq!(pad.endpoint_num(), 1);
        assert_eq!(pad.dci(), 3);
        assert_eq!(pad.max_packet_size(), 8);
        assert_eq!(pad.interval(), 10);
        assert_eq!(pad.report_desc_len(), 101);
    }

    #[test]
    fn trb_roundtrips_through_wire_bytes_and_decodes_events() {
        let cmd = Trb::address_device(0x0010_2000, 3, true);
        let decoded = Trb::from_bytes(cmd.to_bytes());
        assert_eq!(decoded, cmd);
        assert!(decoded.matches_cycle(true));
        assert_eq!(decoded.trb_type(), TRB_TYPE_ADDRESS_DEVICE);

        let evt_trb = Trb::new(
            0x0010_1000,
            (u32::from(COMPLETION_SHORT_PACKET) << 24) | 4,
            (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (3 << 16) | (2 << 24) | 1,
        );
        assert_eq!(
            evt_trb.decode_event(),
            XhciEvent::TransferEvent {
                slot_id: 2,
                endpoint_id: 3,
                completion_code: COMPLETION_SHORT_PACKET,
                residual: 4,
            }
        );
    }

    #[test]
    fn input_context_writes_directly_to_dma_with_64_byte_stride_for_haswell_csz() {
        let mut dma = SinglePageDma::new();
        let ctx = InputContext::new(0, ContextSize::Bytes64);
        ctx.clear(&mut dma).unwrap();
        ctx.set_add_flags(&mut dma, 0b11).unwrap();
        ctx.write_slot_context(&mut dma, 1, UsbSpeed::Full, 1)
            .unwrap();
        ctx.write_ep0_context(&mut dma, 64, 0x0020_0000).unwrap();

        // Input Control Context DW1 @ offset 4
        assert_eq!(
            u32::from_le_bytes(dma.bytes[4..8].try_into().unwrap()),
            0b11
        );
        // Slot Context starts at offset 64 (index 1 * 64), DW1 @ +4 = 68
        assert_eq!(
            u32::from_le_bytes(dma.bytes[68..72].try_into().unwrap()),
            1u32 << 16
        );
        // EP0 Context starts at offset 128 (index 2 * 64), DW1 @ +4 = 132
        let ep0_dw1 = u32::from_le_bytes(dma.bytes[132..136].try_into().unwrap());
        assert_eq!((ep0_dw1 >> 16) & 0xFFFF, 64);
    }
}
