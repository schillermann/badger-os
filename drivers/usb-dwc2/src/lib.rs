//! # `badger-usb-dwc2`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DesignWare Core 2 (DWC2)
//! USB-OTG host driver and HID gamepad poller for Raspberry Pi Zero Rev 1.3 (`BCM2835`).

#![no_std]
#![forbid(unsafe_code)]

pub mod gamepad;
pub mod host;
pub mod regs;

pub use gamepad::{
    Dwc2GamepadDriver, GamepadEnumFault, GamepadLinkInfo, GamepadPollSample, MAX_DWC2_GAMEPADS,
};
pub use host::{Dwc2Clock, Dwc2DmaBuffer, Dwc2Fault, Dwc2Host, FakeDwc2Clock};
pub use regs::{
    Dwc2Endpoint, Dwc2EpType, Dwc2Pid, Dwc2PortStatus, Dwc2Speed, Dwc2SplitRoute, BCM2835_USB_BASE,
    DWC2_MMIO_SPAN, DWC2_SNPSID_PREFIX,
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

    /// Shared simulated DMA RAM backing both [`FakeDwc2Bus`] and [`FakeDwc2DmaBuf`].
    struct FakeDmaRam {
        bytes: [u8; 256],
    }

    impl FakeDmaRam {
        const BUS_ADDR: u32 = 0x4001_8000;

        const fn new() -> Self {
            Self { bytes: [0; 256] }
        }
    }

    /// Deterministic fake [`Dwc2DmaBuffer`] sharing [`FakeDmaRam`] with [`FakeDwc2Bus`].
    struct FakeDwc2DmaBuf<'a>(&'a core::cell::RefCell<FakeDmaRam>);

    impl Dwc2DmaBuffer for FakeDwc2DmaBuf<'_> {
        fn capacity(&self) -> usize {
            256
        }

        fn bus_addr(&self) -> u32 {
            FakeDmaRam::BUS_ADDR
        }

        fn write_from(&mut self, src: &[u8]) {
            let mut ram = self.0.borrow_mut();
            let n = src.len().min(ram.bytes.len());
            ram.bytes[..n].copy_from_slice(&src[..n]);
        }

        fn read_into(&self, dst: &mut [u8]) {
            let ram = self.0.borrow();
            let n = dst.len().min(ram.bytes.len());
            dst[..n].copy_from_slice(&ram.bytes[..n]);
        }
    }

    /// Deterministic fake BCM2835 DWC2 MMIO bus simulating authentic Internal DMA mode
    /// (`GAHBCFG.DMAEN = 1`, `HCDMA`, `HCTSIZ` remaining-byte decrement, atomic `HCINT.CHHLTD`),
    /// root-port attach, control descriptor responses, and Interrupt-IN HID gamepad reports.
    struct FakeDwc2Bus<'a> {
        dma_ram: &'a core::cell::RefCell<FakeDmaRam>,
        gahbcfg: u32,
        hprt: u32,
        grstctl: u32,
        hcfg: u32,
        pcgcctl: u32,
        hcchar: [u32; 2],
        hcint: [u32; 2],
        hctsiz: [u32; 2],
        hcdma: [u32; 2],
        speed_bits: u32,
        rx_queue: [u8; 256],
        rx_len: usize,
        read_pos: usize,
        next_intr_report: Option<[u8; 4]>,
    }

    impl<'a> FakeDwc2Bus<'a> {
        fn with_speed(
            dma_ram: &'a core::cell::RefCell<FakeDmaRam>,
            speed_code: u32,
            connected: bool,
        ) -> Self {
            let speed_bits = speed_code << bits::HPRT_PRTSPD_SHIFT;
            Self {
                dma_ram,
                gahbcfg: 0,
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
                hctsiz: [0; 2],
                hcdma: [0; 2],
                speed_bits,
                rx_queue: [0; 256],
                rx_len: 0,
                read_pos: 0,
                next_intr_report: None,
            }
        }

        fn with_full_speed_hama(dma_ram: &'a core::cell::RefCell<FakeDmaRam>) -> Self {
            Self::with_speed(dma_ram, 1, true)
        }

        fn with_low_speed_hama(dma_ram: &'a core::cell::RefCell<FakeDmaRam>) -> Self {
            Self::with_speed(dma_ram, 2, true)
        }

        fn unplugged(dma_ram: &'a core::cell::RefCell<FakeDmaRam>) -> Self {
            Self::with_speed(dma_ram, 1, false)
        }

        fn attach_full_speed(&mut self) {
            self.speed_bits = 1 << bits::HPRT_PRTSPD_SHIFT;
            self.hprt = bits::HPRT_PRTCONNSTS | self.speed_bits;
        }

        fn detach(&mut self) {
            self.hprt = 0;
        }

        fn gahbcfg(&self) -> u32 {
            self.gahbcfg
        }

        fn hcfg(&self) -> u32 {
            self.hcfg
        }

        fn pcgcctl(&self) -> u32 {
            self.pcgcctl
        }

        fn hcchar(&self, ch: usize) -> u32 {
            self.hcchar[ch]
        }

        fn hcdma(&self, ch: usize) -> u32 {
            self.hcdma[ch]
        }

        fn queue_rx(&mut self, data: &[u8]) {
            self.rx_queue[..data.len()].copy_from_slice(data);
            self.rx_len = data.len();
            self.read_pos = 0;
        }

        fn set_next_gamepad_report(&mut self, report: [u8; 4]) {
            self.next_intr_report = Some(report);
        }

        fn handle_setup(&mut self, setup: [u8; 8]) {
            let b_req = setup[1];
            let w_val = u16::from_le_bytes([setup[2], setup[3]]);
            let w_len = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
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

    impl RpiMmioBus for FakeDwc2Bus<'_> {
        fn read_u32(&self, offset: usize) -> u32 {
            match offset {
                reg::GSNPSID => 0x4F54_280A,
                reg::GAHBCFG => self.gahbcfg,
                reg::GRSTCTL => self.grstctl,
                reg::HPRT => self.hprt,
                x if x == reg::hc(0, reg::HCCHAR) => self.hcchar[0],
                x if x == reg::hc(1, reg::HCCHAR) => self.hcchar[1],
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0],
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1],
                x if x == reg::hc(0, reg::HCTSIZ) => self.hctsiz[0],
                x if x == reg::hc(1, reg::HCTSIZ) => self.hctsiz[1],
                x if x == reg::hc(0, reg::HCDMA) => self.hcdma[0],
                x if x == reg::hc(1, reg::HCDMA) => self.hcdma[1],
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            match offset {
                reg::GAHBCFG => self.gahbcfg = value,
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
                x if x == reg::hc(0, reg::HCTSIZ) => self.hctsiz[0] = value,
                x if x == reg::hc(1, reg::HCTSIZ) => self.hctsiz[1] = value,
                x if x == reg::hc(0, reg::HCDMA) => self.hcdma[0] = value,
                x if x == reg::hc(1, reg::HCDMA) => self.hcdma[1] = value,
                x if x == reg::hc(0, reg::HCCHAR) => {
                    assert_ne!(
                        self.gahbcfg & bits::GAHBCFG_DMAEN,
                        0,
                        "DWC2 DMA mode must enable GAHBCFG.DMAEN before transfers"
                    );
                    assert_eq!(self.hcdma[0], FakeDmaRam::BUS_ADDR);
                    self.hcchar[0] = value & !bits::HCCHAR_CHENA;
                    let req_size = (self.hctsiz[0] & bits::HCTSIZ_XFERSIZE_MASK) as usize;
                    if (value & bits::HCCHAR_EPDIR_IN) != 0 {
                        let remain = self.rx_len.saturating_sub(self.read_pos);
                        let chunk = remain.min(req_size);
                        if chunk > 0 {
                            self.dma_ram.borrow_mut().bytes[..chunk].copy_from_slice(
                                &self.rx_queue[self.read_pos..self.read_pos + chunk],
                            );
                            self.read_pos += chunk;
                        }
                        let left = req_size.saturating_sub(chunk) as u32;
                        self.hctsiz[0] = (self.hctsiz[0] & !bits::HCTSIZ_XFERSIZE_MASK) | left;
                    } else {
                        let pid = (self.hctsiz[0] >> bits::HCTSIZ_PID_SHIFT) & 0x3;
                        if pid == Dwc2Pid::Setup as u32 && req_size == 8 {
                            let mut setup = [0u8; 8];
                            setup.copy_from_slice(&self.dma_ram.borrow().bytes[..8]);
                            self.handle_setup(setup);
                        }
                        self.hctsiz[0] &= !bits::HCTSIZ_XFERSIZE_MASK;
                    }
                    self.hcint[0] = bits::HCINT_XFERCOMPL | bits::HCINT_CHHLTD;
                }
                x if x == reg::hc(1, reg::HCCHAR) => {
                    assert_ne!(self.gahbcfg & bits::GAHBCFG_DMAEN, 0);
                    assert_eq!(self.hcdma[1], FakeDmaRam::BUS_ADDR);
                    self.hcchar[1] = value & !bits::HCCHAR_CHENA;
                    let req_size = (self.hctsiz[1] & bits::HCTSIZ_XFERSIZE_MASK) as usize;
                    if let Some(rep) = self.next_intr_report.take() {
                        let chunk = rep.len().min(req_size);
                        self.dma_ram.borrow_mut().bytes[..chunk].copy_from_slice(&rep[..chunk]);
                        let left = req_size.saturating_sub(chunk) as u32;
                        self.hctsiz[1] = (self.hctsiz[1] & !bits::HCTSIZ_XFERSIZE_MASK) | left;
                        self.hcint[1] = bits::HCINT_XFERCOMPL | bits::HCINT_CHHLTD;
                    } else {
                        self.hcint[1] = bits::HCINT_NAK | bits::HCINT_CHHLTD;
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
    struct SharedFakeDwc2Bus<'a, 'b>(&'a core::cell::RefCell<FakeDwc2Bus<'b>>);

    impl RpiMmioBus for SharedFakeDwc2Bus<'_, '_> {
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
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let bus = core::cell::RefCell::new(FakeDwc2Bus::with_full_speed_hama(&dma_ram));
        let host = Dwc2Host::new(
            SharedFakeDwc2Bus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            100,
        );
        let mut driver = Dwc2GamepadDriver::new(host);

        let snpsid = driver
            .init_and_probe()
            .expect("Hama gamepad should enumerate cleanly over DWC2 DMA");
        assert_eq!(snpsid, 0x4F54_280A);
        assert!(driver.is_connected());
        assert_ne!(bus.borrow().gahbcfg() & bits::GAHBCFG_DMAEN, 0);
        assert_eq!(bus.borrow().hcdma(0), FakeDmaRam::BUS_ADDR);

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
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let bus = core::cell::RefCell::new(FakeDwc2Bus::unplugged(&dma_ram));
        let host = Dwc2Host::new(
            SharedFakeDwc2Bus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            10,
        );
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
    fn enumerates_low_speed_hama_in_internal_dma_mode() {
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let bus = core::cell::RefCell::new(FakeDwc2Bus::with_low_speed_hama(&dma_ram));
        let host = Dwc2Host::new(
            SharedFakeDwc2Bus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            100,
        );
        let mut driver = Dwc2GamepadDriver::new(host);

        let snpsid = driver
            .init_and_probe()
            .expect("Low-Speed Hama gamepad must enumerate in Internal DMA mode");
        assert_eq!(snpsid, 0x4F54_280A);
        assert!(driver.is_connected());
        assert_ne!(bus.borrow().gahbcfg() & bits::GAHBCFG_DMAEN, 0);
        assert_eq!(bus.borrow().hcfg(), bits::HCFG_FSLSPCLKSEL_30_60MHZ);
        assert_eq!(bus.borrow().pcgcctl(), 0);
        assert_ne!(
            bus.borrow().hcchar(0) & bits::HCCHAR_LSPDDEV,
            0,
            "Low-Speed device must set HCCHAR.LSPDDEV"
        );

        // NAK returns Ok(None).
        assert_eq!(driver.poll_gamepad(), Ok(None));

        // Interrupt-IN report decodes cleanly via HCDMA.
        bus.borrow_mut()
            .set_next_gamepad_report([0x00, 0x80, 0x02, 0x00]);
        let state = driver
            .poll_gamepad()
            .expect("Low-Speed interrupt IN should succeed")
            .expect("new gamepad state should be emitted");
        assert_eq!(bus.borrow().hcdma(1), FakeDmaRam::BUS_ADDR);
        assert_eq!(state, GamepadState::new(0, GamepadState::DIR_LEFT, 0x0002));
    }

    #[test]
    fn interrupt_in_retries_frmovrun_and_surfaces_datatglerr_for_caller_resync() {
        /// Minimal bus returning `FRMOVRUN` on poll 0, `DATATGLERR` on poll 1, and `XFERCOMPL` on poll 2.
        struct ErrorSeqBus {
            calls: core::cell::Cell<u32>,
            hcint: core::cell::Cell<u32>,
            hctsiz: core::cell::Cell<u32>,
        }
        impl RpiMmioBus for ErrorSeqBus {
            fn read_u32(&self, offset: usize) -> u32 {
                if offset == reg::hc(1, reg::HCINT) {
                    self.hcint.get()
                } else if offset == reg::hc(1, reg::HCTSIZ) {
                    self.hctsiz.get()
                } else {
                    0
                }
            }
            fn write_u32(&mut self, offset: usize, value: u32) {
                if offset == reg::hc(1, reg::HCTSIZ) {
                    self.hctsiz.set(value);
                } else if offset == reg::hc(1, reg::HCCHAR) && (value & bits::HCCHAR_CHENA) != 0 {
                    let n = self.calls.get();
                    self.calls.set(n + 1);
                    let flags = match n {
                        0 => bits::HCINT_FRMOVRUN | bits::HCINT_CHHLTD,
                        1 => bits::HCINT_DATATGLERR | bits::HCINT_CHHLTD,
                        _ => {
                            self.hctsiz
                                .set(self.hctsiz.get() & !bits::HCTSIZ_XFERSIZE_MASK);
                            bits::HCINT_XFERCOMPL | bits::HCINT_CHHLTD
                        }
                    };
                    self.hcint.set(flags);
                } else if offset == reg::hc(1, reg::HCINT) {
                    self.hcint.set(self.hcint.get() & !value);
                }
            }
            fn aperture_bytes(&self) -> usize {
                DWC2_MMIO_SPAN
            }
        }

        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let bus = ErrorSeqBus {
            calls: core::cell::Cell::new(0),
            hcint: core::cell::Cell::new(0),
            hctsiz: core::cell::Cell::new(0),
        };
        let mut host = Dwc2Host::new(bus, FakeDwc2Clock::new(), FakeDwc2DmaBuf(&dma_ram), 50);
        let ep = Dwc2Endpoint::interrupt(1, Dwc2Speed::Low, 1, 8, None);
        let mut pid = Dwc2Pid::Data0;
        let mut buf = [0u8; 8];

        // Poll 0: transient FRMOVRUN returns Ok(None) without toggling PID.
        assert_eq!(host.interrupt_in(ep, &mut pid, &mut buf), Ok(None));
        assert_eq!(pid, Dwc2Pid::Data0);

        // Poll 1: DATATGLERR surfaces TransactionError without blindly toggling PID.
        assert_eq!(
            host.interrupt_in(ep, &mut pid, &mut buf),
            Err(Dwc2Fault::TransactionError(
                bits::HCINT_DATATGLERR | bits::HCINT_CHHLTD
            ))
        );
        assert_eq!(pid, Dwc2Pid::Data0);

        // Poll 2: succeeds and advances PID to Data1.
        assert_eq!(host.interrupt_in(ep, &mut pid, &mut buf), Ok(Some(8)));
        assert_eq!(pid, Dwc2Pid::Data1);
    }

    /// Standard 25-byte Configuration Descriptor for a USB 2.0 High-Speed 4-Port Hub
    /// (e.g. Belkin FSU407, Single-TT).
    const BELKIN_HS_HUB_CONFIG_DESC: [u8; 25] = [
        // Configuration Descriptor (9 bytes)
        0x09, 0x02, 25, 0x00, 0x01, 0x01, 0x00, 0xE0, 0x32,
        // Interface Descriptor (9 bytes): Hub (0x09), SubClass 0, Protocol 0, 1 endpoint
        0x09, 0x04, 0x00, 0x00, 0x01, 0x09, 0x00, 0x00, 0x00,
        // Endpoint 1 IN (7 bytes): Interrupt status change, MPS=1
        0x07, 0x05, 0x81, 0x03, 0x01, 0x00, 0x0C,
    ];

    /// Standard 9-byte USB 2.0 Hub Descriptor for a 4-port hub (`bNbrPorts = 4`, `bPwrOn2PwrGood = 50` -> 100 ms).
    const BELKIN_HS_HUB_DESC: [u8; 9] = [0x09, 0x29, 0x04, 0x09, 0x00, 0x32, 0x64, 0x00, 0xFF];

    /// Downstream simulated Low-Speed Hama gamepad behind a High-Speed 4-port USB 2.0 Hub.
    struct FakeHubPortDevice {
        connected: bool,
        powered: bool,
        enabled: bool,
        conn_changed: bool,
        reset_changed: bool,
        assigned_addr: u8,
        pending_addr: Option<u8>,
        rx_queue: [u8; 256],
        rx_len: usize,
        read_pos: usize,
        next_intr_report: Option<[u8; 4]>,
    }

    impl FakeHubPortDevice {
        const fn empty() -> Self {
            Self {
                connected: false,
                powered: false,
                enabled: false,
                conn_changed: false,
                reset_changed: false,
                assigned_addr: 0,
                pending_addr: None,
                rx_queue: [0; 256],
                rx_len: 0,
                read_pos: 0,
                next_intr_report: None,
            }
        }

        const fn low_speed_hama() -> Self {
            Self {
                connected: true,
                powered: false,
                enabled: false,
                conn_changed: true,
                reset_changed: false,
                assigned_addr: 0,
                pending_addr: None,
                rx_queue: [0; 256],
                rx_len: 0,
                read_pos: 0,
                next_intr_report: None,
            }
        }

        fn queue_rx(&mut self, data: &[u8]) {
            self.rx_queue[..data.len()].copy_from_slice(data);
            self.rx_len = data.len();
            self.read_pos = 0;
        }
    }

    /// Authentic fake DWC2 MMIO bus simulating a High-Speed USB 2.0 4-Port Hub on the root port
    /// with Transaction Translator Split Transactions (`HCSPLT.SPLTENA`, `SSPLIT` -> `ACK`,
    /// `CSPLIT` -> 1x `NYET` -> `XFERCOMPL`) for Low-Speed downstream Hama controllers.
    struct FakeHighSpeedHubBus<'a> {
        dma_ram: &'a core::cell::RefCell<FakeDmaRam>,
        gahbcfg: u32,
        hprt: u32,
        grstctl: u32,
        hfnum: u32,
        hcchar: [u32; 2],
        hcsplt: [u32; 2],
        hcint: [u32; 2],
        hctsiz: [u32; 2],
        hcdma: [u32; 2],
        hub_addr: u8,
        hub_rx: [u8; 64],
        hub_rx_len: usize,
        hub_rx_pos: usize,
        ports: [FakeHubPortDevice; 4],
        /// Tracks whether the next `CSPLIT` on channel `ch` should emit one `NYET` first.
        pending_nyet: [bool; 2],
        /// Counts total `SSPLIT` and `CSPLIT` transactions observed for assertions.
        ssplit_count: u32,
        csplit_count: u32,
    }

    impl<'a> FakeHighSpeedHubBus<'a> {
        fn new(
            dma_ram: &'a core::cell::RefCell<FakeDmaRam>,
            ports: [FakeHubPortDevice; 4],
        ) -> Self {
            Self {
                dma_ram,
                gahbcfg: 0,
                // High-Speed (speed code 0) connected on root port.
                hprt: bits::HPRT_PRTCONNSTS,
                grstctl: bits::GRSTCTL_AHBIDLE,
                hfnum: 0,
                hcchar: [0; 2],
                hcsplt: [0; 2],
                hcint: [0; 2],
                hctsiz: [0; 2],
                hcdma: [0; 2],
                hub_addr: 0,
                hub_rx: [0; 64],
                hub_rx_len: 0,
                hub_rx_pos: 0,
                ports,
                pending_nyet: [false; 2],
                ssplit_count: 0,
                csplit_count: 0,
            }
        }

        fn hub_queue_rx(&mut self, data: &[u8]) {
            self.hub_rx[..data.len()].copy_from_slice(data);
            self.hub_rx_len = data.len();
            self.hub_rx_pos = 0;
        }

        fn handle_hub_setup(&mut self, setup: [u8; 8]) {
            let req_type = setup[0];
            let req = setup[1];
            let w_val = u16::from_le_bytes([setup[2], setup[3]]);
            let w_idx = u16::from_le_bytes([setup[4], setup[5]]);
            let w_len = usize::from(u16::from_le_bytes([setup[6], setup[7]]));

            match (req_type, req) {
                // Standard GET_DESCRIPTOR (Device / Config)
                (0x80, 0x06) => match w_val >> 8 {
                    0x01 => {
                        // High-Speed USB 2.0 Hub Device Descriptor: bDeviceClass=0x09, MPS0=64.
                        let dev = [18u8, 1, 0x00, 0x02, 0x09, 0x00, 0x01, 64];
                        self.hub_queue_rx(&dev[..w_len.min(dev.len())]);
                    }
                    0x02 => {
                        let n = w_len.min(BELKIN_HS_HUB_CONFIG_DESC.len());
                        self.hub_queue_rx(&BELKIN_HS_HUB_CONFIG_DESC[..n]);
                    }
                    _ => {}
                },
                // Standard SET_ADDRESS
                (0x00, 0x05) => {
                    self.hub_addr = w_val as u8;
                }
                // Hub Class GET_DESCRIPTOR (Hub = 0x29)
                (0xA0, 0x06) if (w_val >> 8) == 0x29 => {
                    let n = w_len.min(BELKIN_HS_HUB_DESC.len());
                    self.hub_queue_rx(&BELKIN_HS_HUB_DESC[..n]);
                }
                // Hub Class SET_FEATURE on downstream port
                (0x23, 0x03) => {
                    if let Some(port) = self.ports.get_mut(usize::from(w_idx).saturating_sub(1)) {
                        match w_val {
                            8 => port.powered = true, // PORT_POWER
                            4 => {
                                // PORT_RESET: immediately complete reset & enable if connected
                                if port.connected && port.powered {
                                    port.enabled = true;
                                    port.reset_changed = true;
                                    port.assigned_addr = 0;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                // Hub Class CLEAR_FEATURE on downstream port
                (0x23, 0x01) => {
                    if let Some(port) = self.ports.get_mut(usize::from(w_idx).saturating_sub(1)) {
                        match w_val {
                            16 => port.conn_changed = false,  // C_PORT_CONNECTION
                            20 => port.reset_changed = false, // C_PORT_RESET
                            _ => {}
                        }
                    }
                }
                // Hub Class GET_PORT_STATUS
                (0xA3, 0x00) => {
                    let mut status = 0u16;
                    let mut change = 0u16;
                    if let Some(port) = self.ports.get(usize::from(w_idx).saturating_sub(1)) {
                        if port.powered {
                            status |= 1 << 8; // PORT_POWER
                        }
                        if port.connected && port.powered {
                            status |= (1 << 0) | (1 << 9); // PORT_CONNECTION | PORT_LOW_SPEED
                        }
                        if port.enabled {
                            status |= 1 << 1; // PORT_ENABLE
                        }
                        if port.conn_changed {
                            change |= 1 << 0; // C_PORT_CONNECTION
                        }
                        if port.reset_changed {
                            change |= 1 << 4; // C_PORT_RESET
                        }
                    }
                    let mut bytes = [0u8; 4];
                    bytes[..2].copy_from_slice(&status.to_le_bytes());
                    bytes[2..4].copy_from_slice(&change.to_le_bytes());
                    self.hub_queue_rx(&bytes);
                }
                _ => {}
            }
        }

        fn handle_downstream_setup(&mut self, port_idx: usize, setup: [u8; 8]) {
            let port = &mut self.ports[port_idx];
            let req = setup[1];
            let w_val = u16::from_le_bytes([setup[2], setup[3]]);
            let w_len = usize::from(u16::from_le_bytes([setup[6], setup[7]]));
            match req {
                0x05 => port.pending_addr = Some(w_val as u8),
                0x06 => match w_val >> 8 {
                    0x01 => {
                        let dev = [18u8, 1, 0x10, 0x01, 0, 0, 0, 8];
                        port.queue_rx(&dev[..w_len.min(dev.len())]);
                    }
                    0x02 => {
                        let n = w_len.min(HAMA_CONFIG_DESC.len());
                        port.queue_rx(&HAMA_CONFIG_DESC[..n]);
                    }
                    0x22 => {
                        let n = w_len.min(HAMA_REPORT_DESC.len());
                        port.queue_rx(&HAMA_REPORT_DESC[..n]);
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        fn handle_split_channel(&mut self, ch: usize, hcchar: u32) {
            let hcsplt = self.hcsplt[ch];
            assert_ne!(hcsplt & bits::HCSPLT_SPLTENA, 0);
            let hub_addr =
                ((hcsplt >> bits::HCSPLT_HUBADDR_SHIFT) & bits::HCSPLT_HUBADDR_MASK) as u8;
            let prt_addr = (hcsplt & bits::HCSPLT_PRTADDR_MASK) as usize;
            assert_eq!(
                hub_addr, self.hub_addr,
                "HCSPLT.HUBADDR must target the HS hub"
            );
            assert!((1..=4).contains(&prt_addr), "HCSPLT.PRTADDR must be 1..=4");
            assert_ne!(
                hcchar & bits::HCCHAR_LSPDDEV,
                0,
                "Low-Speed downstream Hama gamepad must set HCCHAR.LSPDDEV"
            );

            let port_idx = prt_addr - 1;
            let dev_addr = ((hcchar >> bits::HCCHAR_DEVADDR_SHIFT) & 0x7F) as u8;
            assert_eq!(
                dev_addr, self.ports[port_idx].assigned_addr,
                "Downstream device address mismatch on hub port {prt_addr}"
            );

            let is_complete = (hcsplt & bits::HCSPLT_COMPSPLT) != 0;
            let is_in = (hcchar & bits::HCCHAR_EPDIR_IN) != 0;
            let req_size = (self.hctsiz[ch] & bits::HCTSIZ_XFERSIZE_MASK) as usize;

            if !is_complete {
                // SSPLIT: capture SETUP payload if OUT/SETUP.
                // USB 2.0 §11.14.2: Control SSPLIT receives ACK; Periodic Interrupt SSPLIT (ch 1)
                // has NO bus handshake so BCM2835 DWC2 halts with `HCINT_CHHLTD` alone.
                self.ssplit_count += 1;
                if !is_in {
                    let pid = (self.hctsiz[ch] >> bits::HCTSIZ_PID_SHIFT) & 0x3;
                    if pid == Dwc2Pid::Setup as u32 && req_size == 8 {
                        let mut setup = [0u8; 8];
                        setup.copy_from_slice(&self.dma_ram.borrow().bytes[..8]);
                        self.handle_downstream_setup(port_idx, setup);
                    }
                }
                self.pending_nyet[ch] = true;
                self.hcint[ch] = if ch == 1 {
                    bits::HCINT_CHHLTD
                } else {
                    bits::HCINT_ACK | bits::HCINT_CHHLTD
                };
                return;
            }

            // CSPLIT: simulate one authentic Hub TT NYET before completing.
            self.csplit_count += 1;
            if self.pending_nyet[ch] {
                self.pending_nyet[ch] = false;
                self.hcint[ch] = bits::HCINT_NYET | bits::HCINT_CHHLTD;
                return;
            }

            if ch == 1 {
                // Interrupt-IN CSPLIT
                if let Some(rep) = self.ports[port_idx].next_intr_report.take() {
                    let chunk = rep.len().min(req_size);
                    self.dma_ram.borrow_mut().bytes[..chunk].copy_from_slice(&rep[..chunk]);
                    let left = req_size.saturating_sub(chunk) as u32;
                    self.hctsiz[ch] = (self.hctsiz[ch] & !bits::HCTSIZ_XFERSIZE_MASK) | left;
                    self.hcint[ch] = bits::HCINT_XFERCOMPL | bits::HCINT_ACK | bits::HCINT_CHHLTD;
                } else {
                    self.hcint[ch] = bits::HCINT_NAK | bits::HCINT_CHHLTD;
                }
            } else if is_in {
                // Control-IN CSPLIT
                let port = &mut self.ports[port_idx];
                if req_size == 0 {
                    if let Some(new_addr) = port.pending_addr.take() {
                        port.assigned_addr = new_addr;
                    }
                }
                let remain = port.rx_len.saturating_sub(port.read_pos);
                let chunk = remain.min(req_size);
                if chunk > 0 {
                    self.dma_ram.borrow_mut().bytes[..chunk]
                        .copy_from_slice(&port.rx_queue[port.read_pos..port.read_pos + chunk]);
                    port.read_pos += chunk;
                }
                let left = req_size.saturating_sub(chunk) as u32;
                self.hctsiz[ch] = (self.hctsiz[ch] & !bits::HCTSIZ_XFERSIZE_MASK) | left;
                self.hcint[ch] = bits::HCINT_XFERCOMPL | bits::HCINT_ACK | bits::HCINT_CHHLTD;
            } else {
                // Control-OUT / SETUP CSPLIT: verify XferSize == 0 (payload was sent in SSPLIT).
                assert_eq!(
                    req_size, 0,
                    "OUT/SETUP CSPLIT must program HCTSIZ.XferSize = 0"
                );
                self.hcint[ch] = bits::HCINT_XFERCOMPL | bits::HCINT_ACK | bits::HCINT_CHHLTD;
            }
        }
    }

    impl RpiMmioBus for FakeHighSpeedHubBus<'_> {
        fn read_u32(&self, offset: usize) -> u32 {
            match offset {
                reg::GSNPSID => 0x4F54_280A,
                reg::GAHBCFG => self.gahbcfg,
                reg::GRSTCTL => self.grstctl,
                reg::HFNUM => self.hfnum,
                reg::HPRT => self.hprt,
                x if x == reg::hc(0, reg::HCCHAR) => self.hcchar[0],
                x if x == reg::hc(1, reg::HCCHAR) => self.hcchar[1],
                x if x == reg::hc(0, reg::HCSPLT) => self.hcsplt[0],
                x if x == reg::hc(1, reg::HCSPLT) => self.hcsplt[1],
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0],
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1],
                x if x == reg::hc(0, reg::HCTSIZ) => self.hctsiz[0],
                x if x == reg::hc(1, reg::HCTSIZ) => self.hctsiz[1],
                x if x == reg::hc(0, reg::HCDMA) => self.hcdma[0],
                x if x == reg::hc(1, reg::HCDMA) => self.hcdma[1],
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            self.hfnum = self.hfnum.wrapping_add(1);
            match offset {
                reg::GAHBCFG => self.gahbcfg = value,
                reg::GRSTCTL => self.grstctl = bits::GRSTCTL_AHBIDLE,
                reg::HPRT => {
                    let was_reset = (self.hprt & bits::HPRT_PRTRST) != 0;
                    let now_reset = (value & bits::HPRT_PRTRST) != 0;
                    self.hprt = (self.hprt & bits::HPRT_PRTCONNSTS)
                        | (value & (bits::HPRT_PRTPWR | bits::HPRT_PRTRST));
                    if was_reset && !now_reset {
                        self.hprt |= bits::HPRT_PRTENA;
                    }
                }
                x if x == reg::hc(0, reg::HCSPLT) => self.hcsplt[0] = value,
                x if x == reg::hc(1, reg::HCSPLT) => self.hcsplt[1] = value,
                x if x == reg::hc(0, reg::HCINT) => self.hcint[0] &= !value,
                x if x == reg::hc(1, reg::HCINT) => self.hcint[1] &= !value,
                x if x == reg::hc(0, reg::HCTSIZ) => self.hctsiz[0] = value,
                x if x == reg::hc(1, reg::HCTSIZ) => self.hctsiz[1] = value,
                x if x == reg::hc(0, reg::HCDMA) => self.hcdma[0] = value,
                x if x == reg::hc(1, reg::HCDMA) => self.hcdma[1] = value,
                x if x == reg::hc(0, reg::HCCHAR) || x == reg::hc(1, reg::HCCHAR) => {
                    let ch = usize::from(x == reg::hc(1, reg::HCCHAR));
                    self.hcchar[ch] = value & !bits::HCCHAR_CHENA;
                    if (self.hcsplt[ch] & bits::HCSPLT_SPLTENA) != 0 {
                        self.handle_split_channel(ch, value);
                        return;
                    }
                    // Direct High-Speed Hub control transfer on channel 0.
                    assert_eq!(ch, 0);
                    let req_size = (self.hctsiz[0] & bits::HCTSIZ_XFERSIZE_MASK) as usize;
                    if (value & bits::HCCHAR_EPDIR_IN) != 0 {
                        let remain = self.hub_rx_len.saturating_sub(self.hub_rx_pos);
                        let chunk = remain.min(req_size);
                        if chunk > 0 {
                            self.dma_ram.borrow_mut().bytes[..chunk].copy_from_slice(
                                &self.hub_rx[self.hub_rx_pos..self.hub_rx_pos + chunk],
                            );
                            self.hub_rx_pos += chunk;
                        }
                        let left = req_size.saturating_sub(chunk) as u32;
                        self.hctsiz[0] = (self.hctsiz[0] & !bits::HCTSIZ_XFERSIZE_MASK) | left;
                    } else {
                        let pid = (self.hctsiz[0] >> bits::HCTSIZ_PID_SHIFT) & 0x3;
                        if pid == Dwc2Pid::Setup as u32 && req_size == 8 {
                            let mut setup = [0u8; 8];
                            setup.copy_from_slice(&self.dma_ram.borrow().bytes[..8]);
                            self.handle_hub_setup(setup);
                        }
                        self.hctsiz[0] &= !bits::HCTSIZ_XFERSIZE_MASK;
                    }
                    self.hcint[0] = bits::HCINT_XFERCOMPL | bits::HCINT_CHHLTD;
                }
                _ => {}
            }
        }

        fn aperture_bytes(&self) -> usize {
            DWC2_MMIO_SPAN
        }
    }

    struct SharedHubBus<'a, 'b>(&'a core::cell::RefCell<FakeHighSpeedHubBus<'b>>);

    impl RpiMmioBus for SharedHubBus<'_, '_> {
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
    fn enumerates_low_speed_hama_behind_belkin_high_speed_hub_using_split_transactions() {
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let ports = [
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::low_speed_hama(), // Hama controller on hub port 2
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::empty(),
        ];
        let bus = core::cell::RefCell::new(FakeHighSpeedHubBus::new(&dma_ram, ports));
        let host = Dwc2Host::new(
            SharedHubBus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            100,
        );
        let mut driver = Dwc2GamepadDriver::new(host);

        let snpsid = driver
            .init_and_probe()
            .expect("Hama controller behind High-Speed USB 2.0 hub must enumerate via HCSPLT");
        assert_eq!(snpsid, 0x4F54_280A);
        assert!(driver.is_connected());
        assert_eq!(driver.connected_mask(), 0b0001);
        assert_eq!(
            driver.link_info(),
            Some(GamepadLinkInfo::new(1, 8, Dwc2Speed::Low))
        );
        assert!(bus.borrow().ssplit_count > 0);
        assert!(bus.borrow().csplit_count >= bus.borrow().ssplit_count * 2);

        // Interrupt-IN NAK through Split Transaction returns Ok(None).
        assert_eq!(driver.poll_gamepad(), Ok(None));

        // Simulate pressing Up (X=0x80, Y=0x00) + Button 3 on hub port 2.
        bus.borrow_mut().ports[1].next_intr_report = Some([0x80, 0x00, 0x04, 0x00]);
        let state = driver
            .poll_gamepad()
            .expect("Split Interrupt-IN should succeed")
            .expect("new gamepad state should be emitted");
        assert_eq!(state, GamepadState::new(0, GamepadState::DIR_UP, 0x0004));
    }

    #[test]
    fn enumerates_two_hama_controllers_behind_four_port_high_speed_hub() {
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let ports = [
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::low_speed_hama(), // Player 1 on port 2
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::low_speed_hama(), // Player 2 on port 4
        ];
        let bus = core::cell::RefCell::new(FakeHighSpeedHubBus::new(&dma_ram, ports));
        let host = Dwc2Host::new(
            SharedHubBus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            100,
        );
        let mut driver = Dwc2GamepadDriver::new(host);

        driver
            .init_and_probe()
            .expect("Both gamepads behind 4-port hub should enumerate");
        assert_eq!(driver.connected_mask(), 0b0011);

        bus.borrow_mut().ports[1].next_intr_report = Some([0xFF, 0x80, 0x01, 0x00]);
        bus.borrow_mut().ports[3].next_intr_report = Some([0x00, 0x80, 0x02, 0x00]);

        let p1 = driver
            .poll_gamepad_sample_at(0)
            .expect("slot 0 poll")
            .expect("slot 0 sample")
            .state()
            .expect("slot 0 state");
        let p2 = driver
            .poll_gamepad_sample_at(1)
            .expect("slot 1 poll")
            .expect("slot 1 sample")
            .state()
            .expect("slot 1 state");
        assert_eq!(p1, GamepadState::new(0, GamepadState::DIR_RIGHT, 0x0001));
        assert_eq!(p2, GamepadState::new(1, GamepadState::DIR_LEFT, 0x0002));
    }

    #[test]
    fn hotplugs_and_unplugs_gamepad_on_downstream_hub_port() {
        let dma_ram = core::cell::RefCell::new(FakeDmaRam::new());
        let ports = [
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::empty(),
            FakeHubPortDevice::empty(),
        ];
        let bus = core::cell::RefCell::new(FakeHighSpeedHubBus::new(&dma_ram, ports));
        let host = Dwc2Host::new(
            SharedHubBus(&bus),
            FakeDwc2Clock::new(),
            FakeDwc2DmaBuf(&dma_ram),
            100,
        );
        let mut driver = Dwc2GamepadDriver::new(host);

        // Booting with an empty hub reports NotAGamepad yet retains hub state for hot-plug.
        assert_eq!(driver.init_and_probe(), Err(GamepadEnumFault::NotAGamepad));
        assert_eq!(driver.connected_mask(), 0);
        assert!(!driver.check_hotplug());

        // Plug Hama controller into hub port 3.
        {
            let mut b = bus.borrow_mut();
            b.ports[2].connected = true;
            b.ports[2].conn_changed = true;
        }
        assert!(driver.check_hotplug());
        assert_eq!(driver.connected_mask(), 0b0001);

        // Unplug Hama controller from hub port 3.
        {
            let mut b = bus.borrow_mut();
            b.ports[2].connected = false;
            b.ports[2].enabled = false;
            b.ports[2].conn_changed = true;
        }
        assert!(driver.check_hotplug());
        assert_eq!(driver.connected_mask(), 0);
    }
}
