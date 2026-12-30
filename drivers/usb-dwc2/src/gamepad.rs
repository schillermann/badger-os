//! USB HID Gamepad enumerator and poller over [`Dwc2Host`], reusing the shared USB HID
//! descriptor & report parser from `badger-usb-hid` (`GamepadReportLayout`, `UsbHidGamepad`).

use core::fmt;

use badger_compositor::GamepadState;
use badger_rpi::RpiMmioBus;
use badger_usb_hid::{
    GamepadReportLayout, HidDeviceKind, ParsedHidConfig, UsbHidGamepad, UsbSetupPacket,
    HID_GAMEPAD_MAX_REPORT_LEN,
};

use crate::host::{Dwc2Clock, Dwc2DmaBuffer, Dwc2Fault, Dwc2Host};
use crate::regs::{bits, Dwc2Pid, Dwc2Speed};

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

/// Maximum USB Configuration Descriptor bytes fetched during gamepad enumeration.
const MAX_CONFIG_DESC_BYTES: usize = 256;
/// Maximum USB HID Report Descriptor bytes fetched during gamepad enumeration.
const MAX_REPORT_DESC_BYTES: usize = 256;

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

/// Active enumerated USB HID Gamepad endpoint state.
struct BoundGamepad {
    dev_addr: u8,
    speed: Dwc2Speed,
    ep_num: u8,
    mps: u16,
    next_pid: Dwc2Pid,
    datatgl_streak: u8,
    decoder: UsbHidGamepad,
}

/// Explicit lifecycle state of the DWC2 OTG root-port gamepad driver (makes invalid states such as
/// "connected before core init" unrepresentable).
enum GamepadPortState {
    Uninitialized,
    Idle,
    Connected(BoundGamepad),
}

/// High-level USB-OTG HID Gamepad driver for Raspberry Pi Zero Rev 1.3 (`BCM2835` DWC2).
pub struct Dwc2GamepadDriver<B, C, D> {
    host: Dwc2Host<B, C, D>,
    state: GamepadPortState,
}

impl<B, C, D> Dwc2GamepadDriver<B, C, D> {
    /// Code-free primary constructor wrapping a [`Dwc2Host`].
    #[must_use]
    pub const fn new(host: Dwc2Host<B, C, D>) -> Self {
        Self {
            host,
            state: GamepadPortState::Uninitialized,
        }
    }

    /// Returns `true` when an HID gamepad is currently enumerated and ready to poll.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self.state, GamepadPortState::Connected(_))
    }

    /// Returns endpoint/speed metadata for the currently connected HID gamepad, if any.
    #[must_use]
    pub const fn link_info(&self) -> Option<GamepadLinkInfo> {
        match self.state {
            GamepadPortState::Connected(ref pad) => {
                Some(GamepadLinkInfo::new(pad.ep_num, pad.mps, pad.speed))
            }
            GamepadPortState::Uninitialized | GamepadPortState::Idle => None,
        }
    }
}

impl<B: RpiMmioBus, C: Dwc2Clock, D: Dwc2DmaBuffer> Dwc2GamepadDriver<B, C, D> {
    /// Initializes the DWC2 host controller, resets the OTG root port, enumerates an attached
    /// USB HID Gamepad (e.g. Hama Black Force / DragonRise `0079:0006` or standard USB HID
    /// controller), and prepares its Interrupt-IN endpoint for 60 Hz polling.
    pub fn init_and_probe(&mut self) -> Result<u32, GamepadEnumFault> {
        let snpsid = self.host.init_host()?;
        self.state = GamepadPortState::Idle;
        self.probe_port()?;
        Ok(snpsid)
    }

    /// Resets the OTG root port and enumerates an attached USB HID Gamepad without re-resetting
    /// the DWC2 core (suitable for hot-plug detection after [`Self::init_and_probe`]).
    pub fn probe_port(&mut self) -> Result<(), GamepadEnumFault> {
        if matches!(self.state, GamepadPortState::Uninitialized) {
            let _ = self.host.init_host()?;
        }
        self.state = GamepadPortState::Idle;
        let speed = self.host.reset_root_port()?;
        self.enumerate_at_speed(speed)
    }

    /// Lightweight hot-plug check suitable for periodic polling (e.g. every 250 ms) in the main
    /// loop. Reads `HPRT` without stalling the bus when idle; returns `true` whenever connection
    /// state changed (either newly enumerated or disconnected).
    pub fn check_hotplug(&mut self) -> bool {
        match self.state {
            GamepadPortState::Uninitialized => false,
            GamepadPortState::Connected(_) => {
                if !self.host.port_status().is_connected() {
                    self.state = GamepadPortState::Idle;
                    true
                } else {
                    false
                }
            }
            GamepadPortState::Idle => {
                if self.host.port_status().is_connected() {
                    self.probe_port().is_ok()
                } else {
                    false
                }
            }
        }
    }

    /// Enumerates a newly reset root-port device at `speed`.
    pub fn enumerate_at_speed(&mut self, speed: Dwc2Speed) -> Result<(), GamepadEnumFault> {
        let initial_mps = speed.default_ep0_mps();

        // 1. Read first 8 bytes of Device Descriptor to learn actual bMaxPacketSize0.
        let mut dev_desc = [0u8; 8];
        let got = self.host.control_in(
            0,
            speed,
            initial_mps,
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
        self.host.set_address(speed, ep0_mps, dev_addr)?;

        // 3. Read 9-byte Configuration Descriptor header to learn `wTotalLength`.
        let mut cfg_hdr = [0u8; 9];
        let _ = self.host.control_in(
            dev_addr,
            speed,
            ep0_mps,
            UsbSetupPacket::get_config_descriptor(9),
            &mut cfg_hdr,
        )?;
        let total_len = usize::from(u16::from_le_bytes([cfg_hdr[2], cfg_hdr[3]]))
            .clamp(9, MAX_CONFIG_DESC_BYTES);

        // 4. Read full Configuration Descriptor and locate the HID Gamepad interface.
        let mut cfg_buf = [0u8; MAX_CONFIG_DESC_BYTES];
        let cfg_len = self.host.control_in(
            dev_addr,
            speed,
            ep0_mps,
            UsbSetupPacket::get_config_descriptor(total_len as u16),
            &mut cfg_buf[..total_len],
        )?;
        let parsed = ParsedHidConfig::from_bytes(&cfg_buf[..cfg_len]);
        let pad_if = (0..parsed.count())
            .filter_map(|i| parsed.get(i))
            .find(|iface| iface.kind() == HidDeviceKind::Gamepad)
            .ok_or(GamepadEnumFault::NotAGamepad)?;

        // 5. Activate configuration (`SET_CONFIGURATION`).
        let config_val = if parsed.config_value() == 0 {
            1
        } else {
            parsed.config_value()
        };
        self.host
            .set_configuration(dev_addr, speed, ep0_mps, config_val)?;

        // 6. Fetch HID Report Descriptor and parse axis/hat/button bit offsets.
        let report_desc_len =
            usize::from(pad_if.report_desc_len()).clamp(32, MAX_REPORT_DESC_BYTES);
        let mut rep_desc = [0u8; MAX_REPORT_DESC_BYTES];
        let rep_got = self.host.control_in(
            dev_addr,
            speed,
            ep0_mps,
            UsbSetupPacket::get_hid_report_descriptor(
                pad_if.interface_number(),
                report_desc_len as u16,
            ),
            &mut rep_desc[..report_desc_len],
        )?;
        let layout = GamepadReportLayout::parse_report_descriptor(&rep_desc[..rep_got])
            .ok_or(GamepadEnumFault::NotAGamepad)?;

        self.state = GamepadPortState::Connected(BoundGamepad {
            dev_addr,
            speed,
            ep_num: pad_if.endpoint_num(),
            mps: pad_if
                .max_packet_size()
                .clamp(8, HID_GAMEPAD_MAX_REPORT_LEN as u16),
            next_pid: Dwc2Pid::Data0,
            datatgl_streak: 0,
            decoder: UsbHidGamepad::with_layout(layout),
        });
        Ok(())
    }

    /// Polls the enumerated USB HID Gamepad once; returns `Some(GamepadState)` whenever the
    /// controller reports a state change.
    pub fn poll_gamepad(&mut self) -> Result<Option<GamepadState>, Dwc2Fault> {
        Ok(self
            .poll_gamepad_sample()?
            .and_then(GamepadPollSample::state))
    }

    /// Polls the enumerated USB HID Gamepad once and returns both the raw Interrupt-IN report
    /// bytes (up to 8 bytes) and any decoded [`GamepadState`] transition.
    ///
    /// Handles USB 2.0 §8.6.2 `DATATGLERR` resynchronization deterministically: the first
    /// mismatch keeps `next_pid` (standard case where the device flipped its toggle on ACK), and
    /// a second consecutive mismatch toggles `next_pid` (fallback if the device did not flip).
    pub fn poll_gamepad_sample(&mut self) -> Result<Option<GamepadPollSample>, Dwc2Fault> {
        let GamepadPortState::Connected(ref mut pad) = self.state else {
            return Ok(None);
        };
        let mut report = [0u8; HID_GAMEPAD_MAX_REPORT_LEN];
        let req_len = usize::from(pad.mps).min(report.len());
        let got = match self.host.interrupt_in(
            pad.dev_addr,
            pad.speed,
            pad.ep_num,
            pad.mps,
            &mut pad.next_pid,
            &mut report[..req_len],
        ) {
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
        let state = pad.decoder.decode_state(0, &report[..got]);
        Ok(Some(GamepadPollSample::new(raw, copy_len as u8, state)))
    }
}
