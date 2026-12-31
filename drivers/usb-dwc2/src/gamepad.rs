//! USB HID Gamepad enumerator and poller over [`Dwc2Host`], reusing the shared USB HID
//! descriptor & report parser from `badger-usb-hid` (`GamepadReportLayout`, `UsbHidGamepad`),
//! with full USB 2.0 Hub + High-Speed Transaction Translator Split Transaction (`HCSPLT`) support.

use core::fmt;

use badger_compositor::GamepadState;
use badger_rpi::RpiMmioBus;
use badger_usb_hid::{
    GamepadReportLayout, HidDeviceKind, ParsedHidConfig, UsbHidGamepad, UsbSetupPacket,
    HID_GAMEPAD_MAX_REPORT_LEN,
};

use crate::host::{Dwc2Clock, Dwc2DmaBuffer, Dwc2Fault, Dwc2Host};
use crate::regs::{bits, Dwc2Endpoint, Dwc2Pid, Dwc2Speed, Dwc2SplitRoute};

/// Maximum number of simultaneous USB HID gamepads tracked across a USB 2.0 hub.
pub const MAX_DWC2_GAMEPADS: usize = 4;

/// Maximum USB Configuration Descriptor bytes fetched during gamepad/hub enumeration.
const MAX_CONFIG_DESC_BYTES: usize = 256;
/// Maximum USB HID Report Descriptor bytes fetched during gamepad enumeration.
const MAX_REPORT_DESC_BYTES: usize = 256;

// --- USB 2.0 Hub Class Constants (§11.23, §11.24.2) ---
const USB_CLASS_HUB: u8 = 0x09;
const USB_DESC_CONFIGURATION: u8 = 0x02;
const USB_DESC_INTERFACE: u8 = 0x04;
const USB_DESC_HUB: u8 = 0x29;
const MAX_HUB_PORTS: usize = 8;

const HUB_FEAT_PORT_RESET: u16 = 4;
const HUB_FEAT_PORT_POWER: u16 = 8;
const HUB_FEAT_C_PORT_CONNECTION: u16 = 16;
const HUB_FEAT_C_PORT_RESET: u16 = 20;

/// USB 2.0 §7.1.7.3 connect debounce interval (`100 ms`) for downstream hub ports.
const HUB_CONNECT_DEBOUNCE_MS: u32 = 100;
/// Downstream port reset recovery time (`20 ms`, >= USB 2.0 `TRSTRCY` 10 ms).
const HUB_RESET_RECOVERY_US: u32 = 20_000;
/// Maximum polls (`30 * 10 ms = 300 ms`) waiting for a downstream hub port reset to clear.
const HUB_RESET_POLL_LIMIT: u32 = 30;

/// Immutable decoded snapshot of a USB 2.0 Hub `GET_PORT_STATUS` 4-byte response.
#[derive(Clone, Copy)]
struct HubPortStatus {
    status: u16,
    change: u16,
}

impl HubPortStatus {
    const STAT_CONNECTION: u16 = 1 << 0;
    const STAT_ENABLE: u16 = 1 << 1;
    const STAT_RESET: u16 = 1 << 4;
    const STAT_LOW_SPEED: u16 = 1 << 9;
    const STAT_HIGH_SPEED: u16 = 1 << 10;
    const CHANGE_CONNECTION: u16 = 1 << 0;
    const CHANGE_RESET: u16 = 1 << 4;

    const fn from_bytes(raw: [u8; 4]) -> Self {
        Self {
            status: u16::from_le_bytes([raw[0], raw[1]]),
            change: u16::from_le_bytes([raw[2], raw[3]]),
        }
    }

    const fn is_connected(self) -> bool {
        (self.status & Self::STAT_CONNECTION) != 0
    }

    const fn is_enabled(self) -> bool {
        (self.status & Self::STAT_ENABLE) != 0
    }

    const fn is_reset_done(self) -> bool {
        (self.status & Self::STAT_RESET) == 0
            && ((self.change & Self::CHANGE_RESET) != 0 || self.is_enabled())
    }

    const fn connection_changed(self) -> bool {
        (self.change & Self::CHANGE_CONNECTION) != 0
    }

    const fn speed(self) -> Dwc2Speed {
        if (self.status & Self::STAT_LOW_SPEED) != 0 {
            Dwc2Speed::Low
        } else if (self.status & Self::STAT_HIGH_SPEED) != 0 {
            Dwc2Speed::High
        } else {
            Dwc2Speed::Full
        }
    }
}

/// Immutable link metadata of an enumerated USB HID Gamepad endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GamepadLinkInfo {
    ep_num: u8,
    mps: u16,
    speed: Dwc2Speed,
}

impl GamepadLinkInfo {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(ep_num: u8, mps: u16, speed: Dwc2Speed) -> Self {
        Self { ep_num, mps, speed }
    }

    /// Interrupt-IN endpoint number (`1..=15`).
    #[must_use]
    pub const fn endpoint_num(self) -> u8 {
        self.ep_num
    }

    /// Endpoint maximum packet size in bytes.
    #[must_use]
    pub const fn max_packet_size(self) -> u16 {
        self.mps
    }

    /// Negotiated USB speed (`Low`, `Full`, or `High`).
    #[must_use]
    pub const fn speed(self) -> Dwc2Speed {
        self.speed
    }
}

/// Immutable snapshot of one completed Interrupt-IN HID gamepad report (up to 8 raw bytes for
/// diagnostics plus the optional edge-detected [`GamepadState`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GamepadPollSample {
    raw: [u8; 8],
    raw_len: u8,
    state: Option<GamepadState>,
}

impl GamepadPollSample {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(raw: [u8; 8], raw_len: u8, state: Option<GamepadState>) -> Self {
        Self {
            raw,
            raw_len,
            state,
        }
    }

    /// First up to 8 raw bytes of the received HID Interrupt-IN report.
    #[must_use]
    pub const fn raw_bytes(self) -> [u8; 8] {
        self.raw
    }

    /// Number of valid bytes in [`Self::raw_bytes`] (`0..=8`).
    #[must_use]
    pub const fn raw_len(self) -> u8 {
        self.raw_len
    }

    /// Semantic [`GamepadState`] emitted when directions or buttons changed (`None` if unchanged).
    #[must_use]
    pub const fn state(self) -> Option<GamepadState> {
        self.state
    }
}

/// Typed failure returned by [`Dwc2GamepadDriver`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamepadEnumFault {
    /// Underlying DWC2 host transfer or port error.
    Host(Dwc2Fault),
    /// Connected USB device did not expose a valid HID Gamepad interface or Report Descriptor.
    NotAGamepad,
}

impl From<Dwc2Fault> for GamepadEnumFault {
    fn from(err: Dwc2Fault) -> Self {
        Self::Host(err)
    }
}

impl fmt::Display for GamepadEnumFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(err) => write!(f, "DWC2 USB gamepad host fault: {err}"),
            Self::NotAGamepad => f.write_str("attached USB device is not an HID gamepad"),
        }
    }
}

/// Active enumerated USB HID Gamepad endpoint state (either root-attached or behind a hub).
struct BoundGamepad {
    ep: Dwc2Endpoint,
    hub_port: u8,
    next_pid: Dwc2Pid,
    datatgl_streak: u8,
    decoder: UsbHidGamepad,
}

impl BoundGamepad {
    const fn link_info(&self) -> GamepadLinkInfo {
        GamepadLinkInfo::new(self.ep.ep_num(), self.ep.mps(), self.ep.speed())
    }
}

/// Active enumerated USB 2.0 Hub topology on the DWC2 root port.
#[derive(Clone, Copy)]
struct HubTopology {
    ep0: Dwc2Endpoint,
    num_ports: u8,
    next_dev_addr: u8,
    port_connected: [bool; MAX_HUB_PORTS],
}

impl HubTopology {
    const fn new(ep0: Dwc2Endpoint, num_ports: u8) -> Self {
        Self {
            ep0,
            num_ports,
            next_dev_addr: 2,
            port_connected: [false; MAX_HUB_PORTS],
        }
    }

    fn alloc_dev_addr(&mut self, pads: &[Option<BoundGamepad>; MAX_DWC2_GAMEPADS]) -> u8 {
        for _ in 0..126 {
            let candidate = self.next_dev_addr;
            self.next_dev_addr = if self.next_dev_addr >= 127 {
                2
            } else {
                self.next_dev_addr + 1
            };
            let in_use = pads
                .iter()
                .flatten()
                .any(|pad| pad.ep.dev_addr() == candidate);
            if !in_use && candidate != self.ep0.dev_addr() {
                return candidate;
            }
        }
        2
    }

    const fn split_route_for(&self, dev_speed: Dwc2Speed, hub_port: u8) -> Option<Dwc2SplitRoute> {
        if matches!(self.ep0.speed(), Dwc2Speed::High)
            && matches!(dev_speed, Dwc2Speed::Low | Dwc2Speed::Full)
        {
            Some(Dwc2SplitRoute::new(self.ep0.dev_addr(), hub_port))
        } else {
            None
        }
    }
}

/// Explicit lifecycle topology of the DWC2 OTG root port (makes invalid states such as
/// "connected before core init" unrepresentable without large enum variants).
enum PortTopology {
    Uninitialized,
    Idle,
    Direct,
    Hub(HubTopology),
}

/// High-level USB-OTG HID Gamepad driver for Raspberry Pi Zero Rev 1.3 (`BCM2835` DWC2).
///
/// Supports both a directly attached USB HID gamepad on the OTG root port and up to
/// [`MAX_DWC2_GAMEPADS`] USB HID gamepads behind a USB 1.1 or High-Speed USB 2.0 Hub
/// (e.g. Belkin FSU407) via DWC2 Transaction Translator Split Transactions (`HCSPLT`).
pub struct Dwc2GamepadDriver<B, C, D> {
    host: Dwc2Host<B, C, D>,
    topology: PortTopology,
    pads: [Option<BoundGamepad>; MAX_DWC2_GAMEPADS],
}

impl<B, C, D> Dwc2GamepadDriver<B, C, D> {
    /// Code-free primary constructor wrapping a [`Dwc2Host`].
    #[must_use]
    pub const fn new(host: Dwc2Host<B, C, D>) -> Self {
        Self {
            host,
            topology: PortTopology::Uninitialized,
            pads: [None, None, None, None],
        }
    }

    /// Bitmask of currently connected HID gamepad slots (`bit 0` = player 1 .. `bit 3` = player 4).
    #[must_use]
    pub const fn connected_mask(&self) -> u8 {
        if matches!(
            self.topology,
            PortTopology::Uninitialized | PortTopology::Idle
        ) {
            return 0;
        }
        let mut mask = 0u8;
        let mut i = 0usize;
        while i < MAX_DWC2_GAMEPADS {
            if self.pads[i].is_some() {
                mask |= 1u8 << i;
            }
            i += 1;
        }
        mask
    }

    /// Returns `true` when at least one HID gamepad is currently enumerated and ready to poll.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected_mask() != 0
    }

    /// Returns endpoint/speed metadata for the first connected HID gamepad, if any.
    #[must_use]
    pub const fn link_info(&self) -> Option<GamepadLinkInfo> {
        if matches!(
            self.topology,
            PortTopology::Uninitialized | PortTopology::Idle
        ) {
            return None;
        }
        let mut i = 0usize;
        while i < MAX_DWC2_GAMEPADS {
            if let Some(ref pad) = self.pads[i] {
                return Some(pad.link_info());
            }
            i += 1;
        }
        None
    }

    fn clear_pads(&mut self) {
        self.pads = [None, None, None, None];
    }

    fn free_slot(&self) -> Option<usize> {
        self.pads.iter().position(Option::is_none)
    }

    fn detach_hub_port(&mut self, hub_port: u8) {
        for slot in &mut self.pads {
            if let Some(pad) = slot {
                if pad.hub_port == hub_port {
                    *slot = None;
                }
            }
        }
    }
}

impl<B: RpiMmioBus, C: Dwc2Clock, D: Dwc2DmaBuffer> Dwc2GamepadDriver<B, C, D> {
    /// Initializes the DWC2 host controller, resets the OTG root port, enumerates an attached
    /// USB HID Gamepad (directly or behind a USB 2.0 Hub), and prepares Interrupt-IN endpoints.
    pub fn init_and_probe(&mut self) -> Result<u32, GamepadEnumFault> {
        let snpsid = self.host.init_host()?;
        self.clear_pads();
        self.topology = PortTopology::Idle;
        self.probe_port()?;
        Ok(snpsid)
    }

    /// Resets the OTG root port and enumerates an attached USB HID Gamepad or USB 2.0 Hub without
    /// re-resetting the DWC2 core (suitable for hot-plug detection after [`Self::init_and_probe`]).
    pub fn probe_port(&mut self) -> Result<(), GamepadEnumFault> {
        if matches!(self.topology, PortTopology::Uninitialized) {
            let _ = self.host.init_host()?;
        }
        self.clear_pads();
        self.topology = PortTopology::Idle;
        let speed = self.host.reset_root_port()?;
        self.enumerate_at_speed(speed)
    }

    /// Lightweight hot-plug check suitable for periodic polling (e.g. every 250 ms) in the main
    /// loop. Monitors both the root OTG port and any downstream ports of an attached USB Hub;
    /// returns `true` whenever [`Self::connected_mask`] changed.
    pub fn check_hotplug(&mut self) -> bool {
        match self.topology {
            PortTopology::Uninitialized => false,
            PortTopology::Direct => {
                if !self.host.port_status().is_connected() {
                    self.clear_pads();
                    self.topology = PortTopology::Idle;
                    true
                } else {
                    false
                }
            }
            PortTopology::Hub(_) => {
                if !self.host.port_status().is_connected() {
                    let had_pad = self.is_connected();
                    self.clear_pads();
                    self.topology = PortTopology::Idle;
                    had_pad
                } else {
                    self.poll_hub_hotplug()
                }
            }
            PortTopology::Idle => {
                if self.host.port_status().is_connected() {
                    let _ = self.probe_port();
                    self.is_connected()
                } else {
                    false
                }
            }
        }
    }

    /// Enumerates a newly reset root-port device (HID Gamepad or USB 2.0 Hub) at `speed`.
    pub fn enumerate_at_speed(&mut self, speed: Dwc2Speed) -> Result<(), GamepadEnumFault> {
        let initial_mps = speed.default_ep0_mps();
        let addr0 = Dwc2Endpoint::control(0, speed, initial_mps, None);

        // 1. Read first 8 bytes of Device Descriptor to learn bDeviceClass & bMaxPacketSize0.
        let mut dev_desc = [0u8; 8];
        let got = self.host.control_in(
            addr0,
            UsbSetupPacket::get_device_descriptor(8),
            &mut dev_desc,
        )?;
        let ep0_mps = if got >= 8 && dev_desc[7] >= 8 {
            u16::from(dev_desc[7])
        } else {
            initial_mps
        };

        // 2. Assign USB address 1 (`SET_ADDRESS(1)`).
        let dev_addr = 1u8;
        self.host
            .set_address(Dwc2Endpoint::control(0, speed, ep0_mps, None), dev_addr)?;
        let ep0 = Dwc2Endpoint::control(dev_addr, speed, ep0_mps, None);

        // 3. Read full Configuration Descriptor.
        let mut cfg_buf = [0u8; MAX_CONFIG_DESC_BYTES];
        let cfg_len = self.read_full_config_descriptor(ep0, &mut cfg_buf)?;
        let cfg_slice = &cfg_buf[..cfg_len];

        // 4. Branch: USB Hub (`bDeviceClass == 0x09` or Hub interface) vs direct HID Gamepad.
        let is_hub =
            (got >= 5 && dev_desc[4] == USB_CLASS_HUB) || config_has_hub_interface(cfg_slice);
        if is_hub {
            return self.enumerate_hub(ep0, cfg_slice);
        }

        let pad = self.bind_gamepad_from_config(ep0, 0, cfg_slice)?;
        self.clear_pads();
        self.pads[0] = Some(pad);
        self.topology = PortTopology::Direct;
        Ok(())
    }

    /// Polls slot `0` once; returns `Some(GamepadState)` whenever the controller reports a change.
    pub fn poll_gamepad(&mut self) -> Result<Option<GamepadState>, Dwc2Fault> {
        Ok(self
            .poll_gamepad_sample()?
            .and_then(GamepadPollSample::state))
    }

    /// Polls slot `0` once and returns raw bytes + decoded [`GamepadState`] transition.
    pub fn poll_gamepad_sample(&mut self) -> Result<Option<GamepadPollSample>, Dwc2Fault> {
        self.poll_gamepad_sample_at(0)
    }

    /// Polls gamepad `slot` (`0..MAX_DWC2_GAMEPADS`) once and returns both the raw Interrupt-IN
    /// report bytes (up to 8 bytes) and any decoded [`GamepadState`] transition.
    ///
    /// Handles USB 2.0 §8.6.2 `DATATGLERR` resynchronization deterministically: the first
    /// mismatch keeps `next_pid` (standard case where the device flipped its toggle on ACK), and
    /// a second consecutive mismatch toggles `next_pid` (fallback if the device did not flip).
    pub fn poll_gamepad_sample_at(
        &mut self,
        slot: usize,
    ) -> Result<Option<GamepadPollSample>, Dwc2Fault> {
        if matches!(
            self.topology,
            PortTopology::Uninitialized | PortTopology::Idle
        ) || slot >= MAX_DWC2_GAMEPADS
        {
            return Ok(None);
        }
        let Some(ref mut pad) = self.pads[slot] else {
            return Ok(None);
        };

        let mut report = [0u8; HID_GAMEPAD_MAX_REPORT_LEN];
        let req_len = usize::from(pad.ep.mps()).min(report.len());
        let got = match self
            .host
            .interrupt_in(pad.ep, &mut pad.next_pid, &mut report[..req_len])
        {
            Ok(Some(n)) => {
                pad.datatgl_streak = 0;
                n
            }
            Ok(None) => return Ok(None),
            Err(Dwc2Fault::TransactionError(hcint)) if (hcint & bits::HCINT_DATATGLERR) != 0 => {
                pad.datatgl_streak = pad.datatgl_streak.saturating_add(1);
                if (pad.datatgl_streak & 1) == 0 {
                    pad.next_pid = pad.next_pid.toggle();
                }
                return Err(Dwc2Fault::TransactionError(hcint));
            }
            Err(err) => return Err(err),
        };

        let mut raw = [0u8; 8];
        let copy_len = got.min(raw.len());
        raw[..copy_len].copy_from_slice(&report[..copy_len]);
        let state = pad.decoder.decode_state(slot as u8, &report[..got]);
        Ok(Some(GamepadPollSample::new(raw, copy_len as u8, state)))
    }

    fn read_full_config_descriptor(
        &mut self,
        ep0: Dwc2Endpoint,
        cfg_buf: &mut [u8; MAX_CONFIG_DESC_BYTES],
    ) -> Result<usize, Dwc2Fault> {
        let mut cfg_hdr = [0u8; 9];
        let _ =
            self.host
                .control_in(ep0, UsbSetupPacket::get_config_descriptor(9), &mut cfg_hdr)?;
        let total_len = usize::from(u16::from_le_bytes([cfg_hdr[2], cfg_hdr[3]]))
            .clamp(9, MAX_CONFIG_DESC_BYTES);
        self.host.control_in(
            ep0,
            UsbSetupPacket::get_config_descriptor(total_len as u16),
            &mut cfg_buf[..total_len],
        )
    }

    fn bind_gamepad_from_config(
        &mut self,
        ep0: Dwc2Endpoint,
        hub_port: u8,
        cfg_bytes: &[u8],
    ) -> Result<BoundGamepad, GamepadEnumFault> {
        let parsed = ParsedHidConfig::from_bytes(cfg_bytes);
        let pad_if = (0..parsed.count())
            .filter_map(|i| parsed.get(i))
            .find(|iface| iface.kind() == HidDeviceKind::Gamepad)
            .ok_or(GamepadEnumFault::NotAGamepad)?;

        let config_val = if parsed.config_value() == 0 {
            1
        } else {
            parsed.config_value()
        };
        self.host.set_configuration(ep0, config_val)?;

        let report_desc_len =
            usize::from(pad_if.report_desc_len()).clamp(32, MAX_REPORT_DESC_BYTES);
        let mut rep_desc = [0u8; MAX_REPORT_DESC_BYTES];
        let rep_got = self.host.control_in(
            ep0,
            UsbSetupPacket::get_hid_report_descriptor(
                pad_if.interface_number(),
                report_desc_len as u16,
            ),
            &mut rep_desc[..report_desc_len],
        )?;
        let layout = GamepadReportLayout::parse_report_descriptor(&rep_desc[..rep_got])
            .ok_or(GamepadEnumFault::NotAGamepad)?;

        let intr_mps = pad_if
            .max_packet_size()
            .clamp(8, HID_GAMEPAD_MAX_REPORT_LEN as u16);
        let intr_ep = Dwc2Endpoint::interrupt(
            ep0.dev_addr(),
            ep0.speed(),
            pad_if.endpoint_num(),
            intr_mps,
            ep0.split(),
        );

        Ok(BoundGamepad {
            ep: intr_ep,
            hub_port,
            next_pid: Dwc2Pid::Data0,
            datatgl_streak: 0,
            decoder: UsbHidGamepad::with_layout(layout),
        })
    }

    fn enumerate_hub(
        &mut self,
        hub_ep0: Dwc2Endpoint,
        cfg_bytes: &[u8],
    ) -> Result<(), GamepadEnumFault> {
        self.host
            .set_configuration(hub_ep0, config_value_from_bytes(cfg_bytes))?;

        let mut hub_desc = [0u8; 9];
        let desc_got = self.host.control_in(
            hub_ep0,
            UsbSetupPacket::get_hub_descriptor(9),
            &mut hub_desc,
        )?;
        if desc_got < 7 || hub_desc[1] != USB_DESC_HUB {
            return Err(GamepadEnumFault::NotAGamepad);
        }

        let num_ports = hub_desc[2].clamp(1, MAX_HUB_PORTS as u8);
        let pwr_on_ms = (u32::from(hub_desc[5]).saturating_mul(2)).max(100);

        for hp in 1..=num_ports {
            let _ = self.host.control_no_data(
                hub_ep0,
                UsbSetupPacket::set_hub_port_feature(hp, HUB_FEAT_PORT_POWER),
            );
        }
        // Wait bPwrOn2PwrGood + USB 2.0 TATTDB (100 ms) so downstream gamepads power up cleanly.
        self.host
            .delay_us((pwr_on_ms.saturating_add(HUB_CONNECT_DEBOUNCE_MS)).saturating_mul(1_000));

        self.clear_pads();
        let mut hub = HubTopology::new(hub_ep0, num_ports);
        for hp in 1..=num_ports {
            let Ok(port_status) = self.get_hub_port_status(&hub, hp) else {
                continue;
            };
            if !port_status.is_connected() {
                continue;
            }
            hub.port_connected[usize::from(hp - 1)] = true;
            let _ = self.probe_hub_downstream_port(&mut hub, hp);
        }

        self.topology = PortTopology::Hub(hub);
        if self.is_connected() {
            Ok(())
        } else {
            Err(GamepadEnumFault::NotAGamepad)
        }
    }

    fn poll_hub_hotplug(&mut self) -> bool {
        let PortTopology::Hub(mut hub) = self.topology else {
            return false;
        };

        let prev_mask = self.connected_mask();
        for hp in 1..=hub.num_ports {
            let Ok(status) = self.get_hub_port_status(&hub, hp) else {
                continue;
            };
            if status.connection_changed() {
                let _ = self.host.control_no_data(
                    hub.ep0,
                    UsbSetupPacket::clear_hub_port_feature(hp, HUB_FEAT_C_PORT_CONNECTION),
                );
            }
            let idx = usize::from(hp - 1);
            if status.is_connected() != hub.port_connected[idx] || status.connection_changed() {
                hub.port_connected[idx] = status.is_connected();
                self.detach_hub_port(hp);
                if status.is_connected() {
                    self.host
                        .delay_us(HUB_CONNECT_DEBOUNCE_MS.saturating_mul(1_000));
                    let _ = self.probe_hub_downstream_port(&mut hub, hp);
                }
            }
        }

        self.topology = PortTopology::Hub(hub);
        self.connected_mask() != prev_mask
    }

    fn probe_hub_downstream_port(&mut self, hub: &mut HubTopology, hub_port: u8) -> bool {
        let Some(slot) = self.free_slot() else {
            return false;
        };
        let Some(dev_speed) = self.reset_hub_port(hub, hub_port) else {
            return false;
        };
        self.host.delay_us(HUB_RESET_RECOVERY_US);

        let split = hub.split_route_for(dev_speed, hub_port);
        let dev_addr = hub.alloc_dev_addr(&self.pads);
        let Ok(pad) = self.enumerate_downstream_gamepad(dev_addr, dev_speed, split, hub_port)
        else {
            return false;
        };
        self.pads[slot] = Some(pad);
        true
    }

    fn enumerate_downstream_gamepad(
        &mut self,
        dev_addr: u8,
        speed: Dwc2Speed,
        split: Option<Dwc2SplitRoute>,
        hub_port: u8,
    ) -> Result<BoundGamepad, GamepadEnumFault> {
        let initial_mps = speed.default_ep0_mps();
        let addr0 = Dwc2Endpoint::control(0, speed, initial_mps, split);

        let mut dev_desc = [0u8; 8];
        let got = self.host.control_in(
            addr0,
            UsbSetupPacket::get_device_descriptor(8),
            &mut dev_desc,
        )?;
        let ep0_mps = if got >= 8 && dev_desc[7] >= 8 {
            u16::from(dev_desc[7])
        } else {
            initial_mps
        };

        self.host
            .set_address(Dwc2Endpoint::control(0, speed, ep0_mps, split), dev_addr)?;
        let ep0 = Dwc2Endpoint::control(dev_addr, speed, ep0_mps, split);

        let mut cfg_buf = [0u8; MAX_CONFIG_DESC_BYTES];
        let cfg_len = self.read_full_config_descriptor(ep0, &mut cfg_buf)?;
        self.bind_gamepad_from_config(ep0, hub_port, &cfg_buf[..cfg_len])
    }

    fn get_hub_port_status(
        &mut self,
        hub: &HubTopology,
        hub_port: u8,
    ) -> Result<HubPortStatus, Dwc2Fault> {
        let mut raw = [0u8; 4];
        let got = self.host.control_in(
            hub.ep0,
            UsbSetupPacket::get_hub_port_status(hub_port),
            &mut raw,
        )?;
        if got < 4 {
            return Err(Dwc2Fault::TransferTimeout);
        }
        Ok(HubPortStatus::from_bytes(raw))
    }

    fn reset_hub_port(&mut self, hub: &HubTopology, hub_port: u8) -> Option<Dwc2Speed> {
        let _ = self.host.control_no_data(
            hub.ep0,
            UsbSetupPacket::clear_hub_port_feature(hub_port, HUB_FEAT_C_PORT_CONNECTION),
        );
        self.host
            .control_no_data(
                hub.ep0,
                UsbSetupPacket::set_hub_port_feature(hub_port, HUB_FEAT_PORT_RESET),
            )
            .ok()?;

        for _ in 0..HUB_RESET_POLL_LIMIT {
            self.host.delay_us(10_000);
            let Ok(status) = self.get_hub_port_status(hub, hub_port) else {
                return None;
            };
            if status.is_reset_done() {
                let _ = self.host.control_no_data(
                    hub.ep0,
                    UsbSetupPacket::clear_hub_port_feature(hub_port, HUB_FEAT_C_PORT_RESET),
                );
                return status.is_enabled().then_some(status.speed());
            }
        }
        None
    }
}

/// Scans a raw USB Configuration Descriptor buffer for any USB Hub interface (`bInterfaceClass = 0x09`).
fn config_has_hub_interface(buf: &[u8]) -> bool {
    let mut pos = 0usize;
    while pos + 2 <= buf.len() {
        let len = usize::from(buf[pos]);
        if len < 2 || pos + len > buf.len() {
            break;
        }
        if buf[pos + 1] == USB_DESC_INTERFACE && len >= 9 && buf[pos + 5] == USB_CLASS_HUB {
            return true;
        }
        pos += len;
    }
    false
}

/// Extracts `bConfigurationValue` from a Configuration Descriptor header (defaulting to `1`).
const fn config_value_from_bytes(buf: &[u8]) -> u8 {
    if buf.len() >= 6 && buf[1] == USB_DESC_CONFIGURATION && buf[5] != 0 {
        buf[5]
    } else {
        1
    }
}
