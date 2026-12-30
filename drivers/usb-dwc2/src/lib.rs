//! # `badger-usb-dwc2`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DesignWare Core 2 (DWC2)
//! USB-OTG host driver and HID gamepad poller for Raspberry Pi Zero Rev 1.3 (`BCM2835`).

#![no_std]
#![forbid(unsafe_code)]

pub mod gamepad;
pub mod host;
pub mod regs;

pub use gamepad::{Dwc2GamepadDriver, GamepadEnumFault};
pub use host::{Dwc2Clock, Dwc2Fault, Dwc2Host, FakeDwc2Clock};
pub use regs::{
    Dwc2EpType, Dwc2Pid, Dwc2PortStatus, Dwc2Speed, BCM2835_USB_BASE, DWC2_MMIO_SPAN,
    DWC2_SNPSID_PREFIX,
};

#[cfg(test)]
mod tests {
    use badger_compositor::GamepadState;
    use badger_rpi::RpiMmioBus;

    use super::*;
    use crate::regs::{bits, reg};

    /// Standard 41-byte Configuration Descriptor for a Hama / DragonRise `0079:0006` USB gamepad.
    const HAMA_CONFIG_DESC: [u8; 41] = [
        // Configuration Descriptor (9 bytes)
        0x09, 0x02, 41, 0x00, 0x01, 0x01, 0x00, 0x80, 0xFA,
        // Interface Descriptor (9 bytes): HID (0x03), SubClass 0, Protocol 0, 2 endpoints
        0x09, 0x04, 0x00, 0x00, 0x02, 0x03, 0x00, 0x00, 0x00,
        // HID Descriptor (9 bytes): Report Descriptor length = 44 bytes
        0x09, 0x21, 0x10, 0x01, 0x21, 0x01, 0x22, 44, 0x00,
        // Endpoint 1 IN (7 bytes): Interrupt, MPS=8, interval=10ms
        0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x0A,
        // Endpoint 1 OUT (7 bytes): Interrupt, MPS=8
        0x07, 0x05, 0x01, 0x03, 0x08, 0x00, 0x0A,
    ];

    /// Compact valid HID Gamepad Report Descriptor (44 bytes): X/Y 8-bit axes (0..255) + 12 buttons.
    const HAMA_REPORT_DESC: [u8; 44] = [
        0x05, 0x01, // Usage Page (Generic Desktop)
        0x09, 0x04, // Usage (Joystick)
        0xA1, 0x01, // Collection (Application)
        0x09, 0x30, //   Usage (X)
        0x09, 0x31, //   Usage (Y)
        0x15, 0x00, //   Logical Minimum (0)
        0x26, 0xFF, 0x00, // Logical Maximum (255)
        0x75, 0x08, //   Report Size (8)
        0x95, 0x02, //   Report Count (2)
        0x81, 0x02, //   Input (Data, Var, Abs)
        0x05, 0x09, //   Usage Page (Button)
        0x19, 0x01, //   Usage Minimum (1)
        0x29, 0x0C, //   Usage Maximum (12)
        0x15, 0x00, //   Logical Minimum (0)
        0x25, 0x01, //   Logical Maximum (1)
        0x75, 0x01, //   Report Size (1)
        0x95, 0x0C, //   Report Count (12)
        0x81, 0x02, //   Input (Data, Var, Abs)
        0x75, 0x04, //   Report Size (4)
        0x95, 0x01, //   Report Count (1)
        0x81, 0x03, //   Input (Const)
        0xC0, // End Collection
    ];

    /// Deterministic fake BCM2835 DWC2 MMIO bus simulating host reset, root-port attach, control
    /// descriptor responses, and Interrupt-IN HID gamepad reports.
    struct FakeDwc2Bus {
        hprt: u32,
        grstctl: u32,
        hcint: [u32; 2],
        last_setup: [u8; 8],
        setup_words: usize,
        rx_queue: [u8; 256],
        rx_len: usize,
        rx_pos: usize,
        rx_pkt_pending: bool,
        rx_pkt_ch: usize,
        rx_pkt_bytes: usize,
        next_intr_report: Option<[u8; 4]>,
    }

    impl FakeDwc2Bus {
        fn with_hama_gamepad() -> Self {
            Self {
                // Full-speed device connected on root port.
                hprt: bits::HPRT_PRTCONNSTS | (1 << bits::HPRT_PRTSPD_SHIFT),
                grstctl: bits::GRSTCTL_AHBIDLE,
                hcint: [0; 2],
                last_setup: [0; 8],
                setup_words: 0,
                rx_queue: [0; 256],
                rx_len: 0,
                rx_pos: 0,
                rx_pkt_pending: false,
                rx_pkt_ch: 0,
                rx_pkt_bytes: 0,
                next_intr_report: None,
            }
        }

        fn queue_rx(&mut self, data: &[u8]) {
            self.rx_queue[..data.len()].copy_from_slice(data);
            self.rx_len = data.len();
            self.rx_pos = 0;
        }

        fn set_next_gamepad_report(&mut self, report: [u8; 4]) {
            self.next_intr_report = Some(report);
        }

        fn handle_setup(&mut self) {
            let b_req = self.last_setup[1];
            let w_val = u16::from_le_bytes([self.last_setup[2], self.last_setup[3]]);
            let w_len = usize::from(u16::from_le_bytes([self.last_setup[6], self.last_setup[7]]));
            if b_req == 0x06 {
                match w_val >> 8 {
                    0x01 => {
                        let dev = [18u8, 1, 0x10, 0x01, 0, 0, 0, 8];
                        self.queue_rx(&dev[..w_len.min(dev.len())]);
                    }
                    0x02 => {
                        let n = w_len.min(HAMA_CONFIG_DESC.len());
                        self.queue_rx(&HAMA_CONFIG_DESC[..n]);
                    }
                    0x22 => {
                        let n = w_len.min(HAMA_REPORT_DESC.len());
                        self.queue_rx(&HAMA_REPORT_DESC[..n]);
                    }
                    _ => {}
                }
            }
        }
    }

    impl RpiMmioBus for FakeDwc2Bus {
        fn read_u32(&self, offset: usize) -> u32 {
            match offset {
                reg::GSNPSID => 0x4F54_280A,
                reg::GRSTCTL => self.grstctl,
                reg::HPRT => self.hprt,
                reg::GINTSTS => {
                    if self.rx_pkt_pending {
                        bits::GINTSTS_RXFLVL
                    } else {
                        0
                    }
                }
                reg::GRXSTSP => {
                    let ch = self.rx_pkt_ch as u32;
                    let bcnt = self.rx_pkt_bytes as u32;
                    ch | (bcnt << bits::GRXSTSP_BCNT_SHIFT)
                        | (bits::PKTSTS_IN_DATA << bits::GRXSTSP_PKTSTS_SHIFT)
                }
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0],
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1],
                x if x == reg::dfifo(0) || x == reg::dfifo(1) => {
                    let mut word = [0u8; 4];
                    let start = self.rx_pos;
                    for (i, slot) in word.iter_mut().enumerate() {
                        if start + i < self.rx_len {
                            *slot = self.rx_queue[start + i];
                        }
                    }
                    u32::from_le_bytes(word)
                }
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            match offset {
                reg::GRSTCTL => {
                    // Self-clearing reset & FIFO flush bits.
                    self.grstctl = bits::GRSTCTL_AHBIDLE;
                }
                reg::HPRT => {
                    let was_reset = (self.hprt & bits::HPRT_PRTRST) != 0;
                    let now_reset = (value & bits::HPRT_PRTRST) != 0;
                    self.hprt = (self.hprt & bits::HPRT_PRTCONNSTS)
                        | (value & (bits::HPRT_PRTPWR | bits::HPRT_PRTRST))
                        | (1 << bits::HPRT_PRTSPD_SHIFT);
                    if was_reset && !now_reset {
                        self.hprt |= bits::HPRT_PRTENA;
                    }
                }
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0] &= !value,
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1] &= !value,
                x if x == reg::hc(0, reg::HCCHAR) => {
                    let is_in = (value & bits::HCCHAR_EPDIR_IN) != 0;
                    if is_in {
                        let remain = self.rx_len.saturating_sub(self.rx_pos);
                        let mps = (value & bits::HCCHAR_MPS_MASK) as usize;
                        let chunk = remain.min(mps.max(8));
                        self.rx_pkt_pending = chunk > 0;
                        self.rx_pkt_ch = 0;
                        self.rx_pkt_bytes = chunk;
                        self.hcint[0] = bits::HCINT_CHHLTD | bits::HCINT_XFERCOMPL;
                    } else {
                        self.setup_words = 0;
                        self.rx_pkt_pending = false;
                        self.rx_pkt_bytes = 0;
                        self.hcint[0] = bits::HCINT_CHHLTD | bits::HCINT_XFERCOMPL;
                    }
                }
                x if x == reg::dfifo(0) => {
                    let bytes = value.to_le_bytes();
                    if self.setup_words == 0 {
                        self.last_setup[0..4].copy_from_slice(&bytes);
                        self.setup_words = 1;
                    } else if self.setup_words == 1 {
                        self.last_setup[4..8].copy_from_slice(&bytes);
                        self.setup_words = 2;
                        self.handle_setup();
                    }
                }
                x if x == reg::hc(1, reg::HCCHAR) => {
                    if let Some(rep) = self.next_intr_report.take() {
                        self.queue_rx(&rep);
                        self.rx_pkt_pending = true;
                        self.rx_pkt_ch = 1;
                        self.rx_pkt_bytes = rep.len();
                        self.hcint[1] = bits::HCINT_CHHLTD | bits::HCINT_XFERCOMPL;
                    } else {
                        self.rx_pkt_pending = false;
                        self.hcint[1] = bits::HCINT_CHHLTD | bits::HCINT_NAK;
                    }
                }
                _ => {}
            }
        }

        fn aperture_bytes(&self) -> usize {
            DWC2_MMIO_SPAN
        }
    }

    // Because `RpiMmioBus::read_u32` takes `&self`, wrap `FakeDwc2Bus` with interior cursor
    // advancement via `core::cell::Cell` for multi-packet FIFO reads.
    struct StatefulFakeDwc2Bus {
        inner: FakeDwc2Bus,
        read_pos: core::cell::Cell<usize>,
        pkt_pending: core::cell::Cell<bool>,
        pkt_bytes_left: core::cell::Cell<usize>,
    }

    impl StatefulFakeDwc2Bus {
        fn with_hama_gamepad() -> Self {
            Self {
                inner: FakeDwc2Bus::with_hama_gamepad(),
                read_pos: core::cell::Cell::new(0),
                pkt_pending: core::cell::Cell::new(false),
                pkt_bytes_left: core::cell::Cell::new(0),
            }
        }

        fn set_next_gamepad_report(&mut self, report: [u8; 4]) {
            self.inner.set_next_gamepad_report(report);
        }
    }

    impl RpiMmioBus for StatefulFakeDwc2Bus {
        fn read_u32(&self, offset: usize) -> u32 {
            match offset {
                reg::GINTSTS => {
                    if self.pkt_pending.get() {
                        bits::GINTSTS_RXFLVL
                    } else {
                        0
                    }
                }
                reg::GRXSTSP => {
                    self.pkt_pending.set(false);
                    self.inner.read_u32(offset)
                }
                x if x == reg::dfifo(0) || x == reg::dfifo(1) => {
                    let pos = self.read_pos.get();
                    let mut word = [0u8; 4];
                    for (i, slot) in word.iter_mut().enumerate() {
                        if pos + i < self.inner.rx_len {
                            *slot = self.inner.rx_queue[pos + i];
                        }
                    }
                    let left = self.pkt_bytes_left.get();
                    let step = left.min(4);
                    self.read_pos.set(pos + step);
                    self.pkt_bytes_left.set(left - step);
                    u32::from_le_bytes(word)
                }
                _ => self.inner.read_u32(offset),
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            self.inner.rx_pos = self.read_pos.get();
            self.inner.write_u32(offset, value);
            if offset == reg::dfifo(0) && self.inner.setup_words == 2 {
                self.read_pos.set(0);
            }
            if offset == reg::hc(0, reg::HCCHAR) || offset == reg::hc(1, reg::HCCHAR) {
                self.pkt_pending.set(self.inner.rx_pkt_pending);
                self.pkt_bytes_left.set(self.inner.rx_pkt_bytes);
                if offset == reg::hc(1, reg::HCCHAR) && self.inner.rx_pkt_pending {
                    self.read_pos.set(0);
                }
            }
        }

        fn aperture_bytes(&self) -> usize {
            DWC2_MMIO_SPAN
        }
    }

    /// Shared test handle allowing deterministic injection of HID reports & hot-plug port bits
    /// without exposing `host_mut()` / `bus_mut()` encapsulation leaks on production drivers.
    struct SharedFakeDwc2Bus<'a>(&'a core::cell::RefCell<StatefulFakeDwc2Bus>);

    impl RpiMmioBus for SharedFakeDwc2Bus<'_> {
        fn read_u32(&self, offset: usize) -> u32 {
            self.0.borrow().read_u32(offset)
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            self.0.borrow_mut().write_u32(offset, value);
        }

        fn aperture_bytes(&self) -> usize {
            DWC2_MMIO_SPAN
        }
    }

    #[test]
    fn enumerates_hama_usb_gamepad_and_decodes_dpad_and_buttons_over_dwc2() {
        let bus = core::cell::RefCell::new(StatefulFakeDwc2Bus::with_hama_gamepad());
        let host = Dwc2Host::new(SharedFakeDwc2Bus(&bus), FakeDwc2Clock::new(), 100);
        let mut driver = Dwc2GamepadDriver::new(host);

        let snpsid = driver
            .init_and_probe()
            .expect("Hama gamepad should enumerate cleanly over DWC2");
        assert_eq!(snpsid, 0x4F54_280A);
        assert!(driver.is_connected());

        // NAK returns Ok(None) without error.
        assert_eq!(driver.poll_gamepad(), Ok(None));

        // Simulate pushing Right (X = 0xFF, Y = 0x80) + Button 1 (Cross/A).
        bus.borrow_mut()
            .set_next_gamepad_report([0xFF, 0x80, 0x01, 0x00]);
        let state = driver
            .poll_gamepad()
            .expect("interrupt IN should succeed")
            .expect("new gamepad state should be emitted");
        assert_eq!(state, GamepadState::new(0, GamepadState::DIR_RIGHT, 0x0001));
    }

    #[test]
    fn reports_no_device_when_otg_port_is_empty() {
        let mut fake = StatefulFakeDwc2Bus::with_hama_gamepad();
        fake.inner.hprt = 0; // Nothing plugged in
        let bus = core::cell::RefCell::new(fake);
        let host = Dwc2Host::new(SharedFakeDwc2Bus(&bus), FakeDwc2Clock::new(), 10);
        let mut driver = Dwc2GamepadDriver::new(host);

        assert_eq!(
            driver.init_and_probe(),
            Err(GamepadEnumFault::Host(Dwc2Fault::NoDeviceConnected))
        );
        assert!(!driver.is_connected());
        assert!(!driver.check_hotplug());

        // Plugging the Hama gamepad in later triggers enumeration via `check_hotplug`.
        bus.borrow_mut().inner.hprt = bits::HPRT_PRTCONNSTS | (1 << bits::HPRT_PRTSPD_SHIFT);
        assert!(driver.check_hotplug());
        assert!(driver.is_connected());

        // Unplugging clears the bound gamepad cleanly.
        bus.borrow_mut().inner.hprt = 0;
        assert!(driver.check_hotplug());
        assert!(!driver.is_connected());
    }
}
