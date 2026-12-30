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

    /// Deterministic fake BCM2835 DWC2 MMIO bus simulating true PIO/Slave mode (no auto-`CHHLTD`
    /// on `XFERCOMPL`/`NAK`), root-port attach, control descriptor responses, and Interrupt-IN
    /// HID gamepad reports.
    struct FakeDwc2Bus {
        hprt: u32,
        grstctl: u32,
        hcfg: u32,
        pcgcctl: u32,
        hcchar: [u32; 2],
        hcint: [u32; 2],
        speed_bits: u32,
        halt_requests: u32,
        last_setup: [u8; 8],
        setup_words: usize,
        rx_queue: [u8; 256],
        rx_len: usize,
        read_pos: core::cell::Cell<usize>,
        pkt_pending: core::cell::Cell<bool>,
        pkt_ch: usize,
        pkt_bytes_left: core::cell::Cell<usize>,
        next_intr_report: Option<[u8; 4]>,
    }

    impl FakeDwc2Bus {
        fn with_speed(speed_code: u32, connected: bool) -> Self {
            let speed_bits = speed_code << bits::HPRT_PRTSPD_SHIFT;
            Self {
                hprt: if connected {
                    bits::HPRT_PRTCONNSTS | speed_bits
                } else {
                    0
                },
                grstctl: bits::GRSTCTL_AHBIDLE,
                hcfg: 0xFFFF_FFFF,
                pcgcctl: 0xFFFF_FFFF,
                hcchar: [0; 2],
                hcint: [0; 2],
                speed_bits,
                halt_requests: 0,
                last_setup: [0; 8],
                setup_words: 0,
                rx_queue: [0; 256],
                rx_len: 0,
                read_pos: core::cell::Cell::new(0),
                pkt_pending: core::cell::Cell::new(false),
                pkt_ch: 0,
                pkt_bytes_left: core::cell::Cell::new(0),
                next_intr_report: None,
            }
        }

        fn with_full_speed_hama() -> Self {
            Self::with_speed(1, true)
        }

        fn with_low_speed_hama() -> Self {
            Self::with_speed(2, true)
        }

        fn unplugged() -> Self {
            Self::with_speed(1, false)
        }

        fn attach_full_speed(&mut self) {
            self.speed_bits = 1 << bits::HPRT_PRTSPD_SHIFT;
            self.hprt = bits::HPRT_PRTCONNSTS | self.speed_bits;
        }

        fn detach(&mut self) {
            self.hprt = 0;
        }

        fn hcfg(&self) -> u32 {
            self.hcfg
        }

        fn pcgcctl(&self) -> u32 {
            self.pcgcctl
        }

        fn halt_requests(&self) -> u32 {
            self.halt_requests
        }

        fn hcchar(&self, ch: usize) -> u32 {
            self.hcchar[ch]
        }

        fn queue_rx(&mut self, data: &[u8]) {
            self.rx_queue[..data.len()].copy_from_slice(data);
            self.rx_len = data.len();
            self.read_pos.set(0);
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
                    if self.pkt_pending.get() {
                        bits::GINTSTS_RXFLVL
                    } else {
                        0
                    }
                }
                reg::GRXSTSP => {
                    self.pkt_pending.set(false);
                    let ch = self.pkt_ch as u32;
                    let bcnt = self.pkt_bytes_left.get() as u32;
                    ch | (bcnt << bits::GRXSTSP_BCNT_SHIFT)
                        | (bits::PKTSTS_IN_DATA << bits::GRXSTSP_PKTSTS_SHIFT)
                }
                x if x == reg::hc(0, reg::HCCHAR) => self.hcchar[0],
                x if x == reg::hc(1, reg::HCCHAR) => self.hcchar[1],
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0],
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1],
                x if x == reg::dfifo(0) || x == reg::dfifo(1) => {
                    let pos = self.read_pos.get();
                    let mut word = [0u8; 4];
                    for (i, slot) in word.iter_mut().enumerate() {
                        if pos + i < self.rx_len {
                            *slot = self.rx_queue[pos + i];
                        }
                    }
                    let left = self.pkt_bytes_left.get();
                    let step = left.min(4);
                    self.read_pos.set(pos + step);
                    self.pkt_bytes_left.set(left - step);
                    u32::from_le_bytes(word)
                }
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            match offset {
                reg::HCFG => self.hcfg = value,
                reg::PCGCCTL => self.pcgcctl = value,
                reg::GRSTCTL => self.grstctl = bits::GRSTCTL_AHBIDLE,
                reg::HPRT => {
                    let was_reset = (self.hprt & bits::HPRT_PRTRST) != 0;
                    let now_reset = (value & bits::HPRT_PRTRST) != 0;
                    self.hprt = (self.hprt & bits::HPRT_PRTCONNSTS)
                        | (value & (bits::HPRT_PRTPWR | bits::HPRT_PRTRST))
                        | self.speed_bits;
                    if was_reset && !now_reset {
                        self.hprt |= bits::HPRT_PRTENA;
                    }
                }
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0] &= !value,
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1] &= !value,
                x if x == reg::hc(0, reg::HCCHAR) => {
                    if (value & bits::HCCHAR_CHDIS) != 0 {
                        self.halt_requests += 1;
                        self.hcchar[0] = value & !bits::HCCHAR_CHENA;
                        self.hcint[0] |= bits::HCINT_CHHLTD;
                        return;
                    }
                    self.hcchar[0] = value;
                    if (value & bits::HCCHAR_EPDIR_IN) != 0 {
                        let remain = self.rx_len.saturating_sub(self.read_pos.get());
                        let mps = (value & bits::HCCHAR_MPS_MASK) as usize;
                        let chunk = remain.min(mps.max(8));
                        self.pkt_pending.set(chunk > 0);
                        self.pkt_ch = 0;
                        self.pkt_bytes_left.set(chunk);
                    } else {
                        self.setup_words = 0;
                        self.pkt_pending.set(false);
                        self.pkt_bytes_left.set(0);
                    }
                    self.hcint[0] = bits::HCINT_XFERCOMPL;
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
                    if (value & bits::HCCHAR_CHDIS) != 0 {
                        self.halt_requests += 1;
                        self.hcchar[1] = value & !bits::HCCHAR_CHENA;
                        self.hcint[1] |= bits::HCINT_CHHLTD;
                        return;
                    }
                    self.hcchar[1] = value;
                    if let Some(rep) = self.next_intr_report.take() {
                        self.queue_rx(&rep);
                        self.pkt_pending.set(true);
                        self.pkt_ch = 1;
                        self.pkt_bytes_left.set(rep.len());
                        self.hcint[1] = bits::HCINT_XFERCOMPL;
                    } else {
                        self.pkt_pending.set(false);
                        self.hcint[1] = bits::HCINT_NAK;
                    }
                }
                _ => {}
            }
        }

        fn aperture_bytes(&self) -> usize {
            DWC2_MMIO_SPAN
        }
    }

    /// Shared test handle allowing deterministic injection of HID reports & hot-plug port bits
    /// without exposing `host_mut()` / `bus_mut()` encapsulation leaks on production drivers.
    struct SharedFakeDwc2Bus<'a>(&'a core::cell::RefCell<FakeDwc2Bus>);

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
        let bus = core::cell::RefCell::new(FakeDwc2Bus::with_full_speed_hama());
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
        let bus = core::cell::RefCell::new(FakeDwc2Bus::unplugged());
        let host = Dwc2Host::new(SharedFakeDwc2Bus(&bus), FakeDwc2Clock::new(), 10);
        let mut driver = Dwc2GamepadDriver::new(host);

        assert_eq!(
            driver.init_and_probe(),
            Err(GamepadEnumFault::Host(Dwc2Fault::NoDeviceConnected))
        );
        assert!(!driver.is_connected());
        assert!(!driver.check_hotplug());

        // Plugging the Hama gamepad in later triggers enumeration via `check_hotplug`.
        bus.borrow_mut().attach_full_speed();
        assert!(driver.check_hotplug());
        assert!(driver.is_connected());

        // Unplugging clears the bound gamepad cleanly.
        bus.borrow_mut().detach();
        assert!(driver.check_hotplug());
        assert!(!driver.is_connected());
    }

    #[test]
    fn enumerates_low_speed_hama_in_true_pio_slave_mode_without_auto_halt() {
        let bus = core::cell::RefCell::new(FakeDwc2Bus::with_low_speed_hama());
        let host = Dwc2Host::new(SharedFakeDwc2Bus(&bus), FakeDwc2Clock::new(), 100);
        let mut driver = Dwc2GamepadDriver::new(host);

        let snpsid = driver
            .init_and_probe()
            .expect("Low-Speed Hama gamepad must enumerate in PIO Slave mode without auto-CHHLTD");
        assert_eq!(snpsid, 0x4F54_280A);
        assert!(driver.is_connected());
        assert_eq!(bus.borrow().hcfg(), bits::HCFG_FSLSPCLKSEL_30_60MHZ);
        assert_eq!(bus.borrow().pcgcctl(), 0);
        assert!(
            bus.borrow().halt_requests() > 0,
            "PIO Slave mode must explicitly issue CHDIS+CHENA halts"
        );
        assert_ne!(
            bus.borrow().hcchar(0) & bits::HCCHAR_LSPDDEV,
            0,
            "Low-Speed device must set HCCHAR.LSPDDEV"
        );

        // NAK without auto-CHHLTD must cleanly halt the channel and return Ok(None).
        assert_eq!(driver.poll_gamepad(), Ok(None));

        // Interrupt-IN report without auto-CHHLTD must decode cleanly.
        bus.borrow_mut()
            .set_next_gamepad_report([0x00, 0x80, 0x02, 0x00]);
        let state = driver
            .poll_gamepad()
            .expect("Low-Speed interrupt IN should succeed")
            .expect("new gamepad state should be emitted");
        assert_eq!(state, GamepadState::new(0, GamepadState::DIR_LEFT, 0x0002));
    }

    #[test]
    fn interrupt_in_toggles_pid_and_recovers_on_data_toggle_error() {
        /// Minimal bus returning `DATATGLERR` on the first Interrupt-IN and `XFERCOMPL` on the second.
        struct ToggleErrorBus {
            calls: core::cell::Cell<u32>,
            hcint: core::cell::Cell<u32>,
        }
        impl RpiMmioBus for ToggleErrorBus {
            fn read_u32(&self, offset: usize) -> u32 {
                if offset == reg::hc(1, reg::HCINT) {
                    self.hcint.get()
                } else {
                    0
                }
            }
            fn write_u32(&mut self, offset: usize, value: u32) {
                if offset == reg::hc(1, reg::HCCHAR) && (value & bits::HCCHAR_CHENA) != 0 {
                    if (value & bits::HCCHAR_CHDIS) != 0 {
                        self.hcint.set(self.hcint.get() | bits::HCINT_CHHLTD);
                        return;
                    }
                    let n = self.calls.get();
                    self.calls.set(n + 1);
                    if n == 0 {
                        self.hcint.set(bits::HCINT_DATATGLERR);
                    } else {
                        self.hcint.set(bits::HCINT_XFERCOMPL);
                    }
                } else if offset == reg::hc(1, reg::HCINT) {
                    self.hcint.set(self.hcint.get() & !value);
                }
            }
            fn aperture_bytes(&self) -> usize {
                DWC2_MMIO_SPAN
            }
        }

        let bus = ToggleErrorBus {
            calls: core::cell::Cell::new(0),
            hcint: core::cell::Cell::new(0),
        };
        let mut host = Dwc2Host::new(bus, FakeDwc2Clock::new(), 50);
        let mut pid = Dwc2Pid::Data0;
        let mut buf = [0u8; 8];

        // First poll hits DATATGLERR -> toggles PID to Data1 and returns Ok(None) instead of wedging.
        assert_eq!(
            host.interrupt_in(1, Dwc2Speed::Low, 1, 8, &mut pid, &mut buf),
            Ok(None)
        );
        assert_eq!(pid, Dwc2Pid::Data1);

        // Next poll succeeds with the resynchronized PID and advances to Data0.
        assert_eq!(
            host.interrupt_in(1, Dwc2Speed::Low, 1, 8, &mut pid, &mut buf),
            Ok(Some(0))
        );
        assert_eq!(pid, Dwc2Pid::Data0);
    }
}
