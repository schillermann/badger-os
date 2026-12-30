//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap USB 2.0 control setup packets and
//! HID 1.11 interface descriptor parsing shared across xHCI and DWC2 host drivers.

#![forbid(unsafe_code)]

/// Maximum HID endpoints discovered from a single USB configuration descriptor.
pub const MAX_CONFIG_HID_INTERFACES: usize = 4;

// --- USB Descriptor Types & HID Protocol Constants ---
const USB_DESC_CONFIGURATION: u8 = 0x02;
const USB_DESC_INTERFACE: u8 = 0x04;
const USB_DESC_ENDPOINT: u8 = 0x05;
const USB_DESC_HID: u8 = 0x21;
const USB_DESC_HID_REPORT: u8 = 0x22;
const USB_CLASS_HID: u8 = 0x03;
const USB_SUBCLASS_NONE: u8 = 0x00;
const USB_SUBCLASS_BOOT: u8 = 0x01;
const USB_PROTO_NONE: u8 = 0x00;
const USB_PROTO_KEYBOARD: u8 = 0x01;
const USB_PROTO_MOUSE: u8 = 0x02;
const USB_EP_ATTR_INTERRUPT: u8 = 0x03;
const USB_EP_DIR_IN: u8 = 0x80;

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

    /// Little-endian 64-bit representation embedded directly in `SetupStage.param` or DWC2 FIFOs.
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

/// Immutable result of parsing a USB Configuration Descriptor for HID interfaces.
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

    /// Number of discovered HID interfaces (`0..=4`).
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
    /// Parses a raw USB Configuration Descriptor blob, extracting `bConfigurationValue` and every
    /// default-setting (`bAlternateSetting == 0`) HID Boot Protocol Keyboard (`03/01/01`), Mouse
    /// (`03/01/02`), or Non-Boot HID Gamepad candidate (`03/00/00`) interface with its Interrupt-IN
    /// endpoint and HID Report Descriptor length.
    #[must_use]
    pub fn from_bytes(buf: &[u8]) -> Self {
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
                        let is_intr_in = (ep_addr & USB_EP_DIR_IN) != 0
                            && (attrs & 0x03) == USB_EP_ATTR_INTERRUPT;
                        let ep_num = ep_addr & 0x0F;
                        if is_intr_in && ep_num > 0 && mps > 0 && count < MAX_CONFIG_HID_INTERFACES
                        {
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

        Self {
            config_value,
            interfaces,
            count,
        }
    }
}

/// Alias for [`ParsedHidConfig::from_bytes`].
#[must_use]
pub fn parse_hid_boot_interfaces(buf: &[u8]) -> ParsedHidConfig {
    ParsedHidConfig::from_bytes(buf)
}
