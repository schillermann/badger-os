//! USB HID Gamepad enumerator and poller over [`Dwc2Host`], reusing the battle-tested USB HID
//! descriptor & report parser from `badger-usb-xhci` (`GamepadReportLayout`, `UsbHidGamepad`).

use core::fmt;

use badger_compositor::GamepadState;
use badger_rpi::RpiMmioBus;
use badger_usb_xhci::{
    parse_hid_boot_interfaces, GamepadReportLayout, HidDeviceKind, UsbHidGamepad, UsbSetupPacket,
    HID_GAMEPAD_MAX_REPORT_LEN,
};

use crate::host::{Dwc2Clock, Dwc2Fault, Dwc2Host};
use crate::regs::{Dwc2Pid, Dwc2Speed};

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
    decoder: UsbHidGamepad,
}

/// High-level USB-OTG HID Gamepad driver for Raspberry Pi Zero Rev 1.3 (`BCM2835` DWC2).
pub struct Dwc2GamepadDriver<B, C> {
    host: Dwc2Host<B, C>,
    host_ready: bool,
    gamepad: Option<BoundGamepad>,
}

impl<B, C> Dwc2GamepadDriver<B, C> {
    /// Code-free primary constructor wrapping an initialized or uninitialized [`Dwc2Host`].
    #[must_use]
    pub const fn new(host: Dwc2Host<B, C>) -> Self {
        Self {
            host,
            host_ready: false,
            gamepad: None,
        }
    }

    /// Returns `true` when the DWC2 host controller has completed core initialization.
    #[must_use]
    pub const fn is_host_ready(&self) -> bool {
        self.host_ready
    }

    /// Returns `true` when an HID gamepad is currently enumerated and ready to poll.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.gamepad.is_some()
    }

    /// Shared reference to the underlying [`Dwc2Host`].
    #[must_use]
    pub const fn host(&self) -> &Dwc2Host<B, C> {
        &self.host
    }

    /// Mutable reference to the underlying [`Dwc2Host`].
    pub fn host_mut(&mut self) -> &mut Dwc2Host<B, C> {
        &mut self.host
    }
}

impl<B: RpiMmioBus, C: Dwc2Clock> Dwc2GamepadDriver<B, C> {
    /// Initializes the DWC2 host controller, resets the OTG root port, enumerates an attached
    /// USB HID Gamepad (e.g. Hama Black Force / DragonRise `0079:0006` or standard USB HID
    /// controller), and prepares its Interrupt-IN endpoint for 60 Hz polling.
    pub fn init_and_probe(&mut self) -> Result<u32, GamepadEnumFault> {
        let snpsid = self.host.init_host()?;
        self.host_ready = true;
        self.probe_port()?;
        Ok(snpsid)
    }

    /// Resets the OTG root port and enumerates an attached USB HID Gamepad without re-resetting
    /// the DWC2 core (suitable for hot-plug detection after [`Self::init_and_probe`]).
    pub fn probe_port(&mut self) -> Result<(), GamepadEnumFault> {
        if !self.host_ready {
            let _ = self.host.init_host()?;
            self.host_ready = true;
        }
        self.gamepad = None;
        let speed = self.host.reset_root_port()?;
        self.enumerate_at_speed(speed)
    }

    /// Lightweight hot-plug check suitable for periodic polling (e.g. every 250 ms) in the main
    /// loop. Reads `HPRT` without stalling the bus when idle; returns `true` whenever connection
    /// state changed (either newly enumerated or disconnected).
    pub fn check_hotplug(&mut self) -> bool {
        if !self.host_ready {
            return false;
        }
        let port_connected = self.host.port_status().is_connected();
        if self.gamepad.is_some() {
            if !port_connected {
                self.gamepad = None;
                return true;
            }
            return false;
        }
        if port_connected {
            return self.probe_port().is_ok();
        }
        false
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
        self.host.control_no_data(
            0,
            speed,
            ep0_mps,
            UsbSetupPacket::new(0x00, 0x05, u16::from(dev_addr), 0, 0),
        )?;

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
        let parsed = parse_hid_boot_interfaces(&cfg_buf[..cfg_len]);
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
        self.host.control_no_data(
            dev_addr,
            speed,
            ep0_mps,
            UsbSetupPacket::set_configuration(config_val),
        )?;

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

        self.gamepad = Some(BoundGamepad {
            dev_addr,
            speed,
            ep_num: pad_if.endpoint_num(),
            mps: pad_if
                .max_packet_size()
                .clamp(8, HID_GAMEPAD_MAX_REPORT_LEN as u16),
            next_pid: Dwc2Pid::Data0,
            decoder: UsbHidGamepad::with_layout(layout),
        });
        Ok(())
    }

    /// Polls the enumerated USB HID Gamepad once; returns `Some(GamepadState)` whenever the
    /// controller reports a state change.
    pub fn poll_gamepad(&mut self) -> Result<Option<GamepadState>, Dwc2Fault> {
        let Some(ref mut pad) = self.gamepad else {
            return Ok(None);
        };
        let mut report = [0u8; HID_GAMEPAD_MAX_REPORT_LEN];
        let req_len = usize::from(pad.mps).min(report.len());
        let Some(got) = self.host.interrupt_in(
            pad.dev_addr,
            pad.speed,
            pad.ep_num,
            pad.mps,
            &mut pad.next_pid,
            &mut report[..req_len],
        )?
        else {
            return Ok(None);
        };
        Ok(pad.decoder.decode_state(0, &report[..got]))
    }
}
