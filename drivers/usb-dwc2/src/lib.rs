//! # `badger-usb-dwc2`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DesignWare Core 2 (DWC2)
//! USB-OTG host driver and HID gamepad poller for Raspberry Pi Zero Rev 1.3 (`BCM2835`).

#![no_std]
#![forbid(unsafe_code)]

pub mod gamepad;
pub mod host;
pub mod regs;

pub use gamepad::{Dwc2GamepadDriver, GamepadEnumFault, GamepadLinkInfo, GamepadPollSample};
pub use host::{Dwc2Clock, Dwc2DmaBuffer, Dwc2Fault, Dwc2Host, FakeDwc2Clock};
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
        let mut pid = Dwc2Pid::Data0;
        let mut buf = [0u8; 8];

        // Poll 0: transient FRMOVRUN returns Ok(None) without toggling PID.
        assert_eq!(
            host.interrupt_in(1, Dwc2Speed::Low, 1, 8, &mut pid, &mut buf),
            Ok(None)
        );
        assert_eq!(pid, Dwc2Pid::Data0);

        // Poll 1: DATATGLERR surfaces TransactionError without blindly toggling PID.
        assert_eq!(
            host.interrupt_in(1, Dwc2Speed::Low, 1, 8, &mut pid, &mut buf),
            Err(Dwc2Fault::TransactionError(
                bits::HCINT_DATATGLERR | bits::HCINT_CHHLTD
            ))
        );
        assert_eq!(pid, Dwc2Pid::Data0);

        // Poll 2: succeeds and advances PID to Data1.
        assert_eq!(
            host.interrupt_in(1, Dwc2Speed::Low, 1, 8, &mut pid, &mut buf),
            Ok(Some(8))
        );
        assert_eq!(pid, Dwc2Pid::Data1);
    }
}
