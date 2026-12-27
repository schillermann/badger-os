//! Thin bare-metal x86_64 HID-over-I²C 1.0 touchscreen hardware bridge (`profile-desktop`, `R3`,
//! `R10`, `R15`).
//!
//! Binds ACPI-discovered Intel LPSS Synopsys DesignWare I²C hosts (`INT33C2`/`INT33C3`, with PCI
//! ECAM `8086:9c61`/`9c62` fallback) and `PNP0C50`/`NTRG0001` touchscreen targets behind named
//! envelopes [`X86DesignWareI2c`] and [`X86I2cTouchInput`] (generic depth `<= 2`).

use badger_i2c_hid::{
    DesignWareI2c, I2cAddress, I2cBus, I2cFault, I2cHidTouch, TouchEvent, DESIGNWARE_MMIO_SPAN,
};
use badger_x86_64::{
    AcpiBoardTopology, AcpiI2cHost, BoundedMmio, EcamConfigSpace, MmioBus, PciEcamScanner,
    MAX_ACPI_I2C_HOSTS,
};

use crate::display::{ConsoleInput, ConsoleInputEvent};
use crate::dma_pool::hardware_nano_clock;
use crate::{trap, HardwareMmioBus};

/// Minimum APIC timer ticks between idle I²C-HID polls (`1 * 10 ms = 10 ms` -> 100 Hz cadence,
/// matching N-trig digitizer scan rate).
const POLL_TICK_INTERVAL: u64 = 1;
/// Maximum total I²C-HID frames read in a single 10 ms APIC tick before yielding to rendering.
const MAX_FRAMES_PER_TICK: usize = 8;

/// Named DesignWare I²C bus envelope capping generic depth at 2 layers (`R15`).
struct X86DesignWareI2c {
    inner: DesignWareI2c<'static, BoundedMmio<HardwareMmioBus>>,
}

impl X86DesignWareI2c {
    const fn new(inner: DesignWareI2c<'static, BoundedMmio<HardwareMmioBus>>) -> Self {
        Self { inner }
    }
}

impl I2cBus for X86DesignWareI2c {
    fn write(&mut self, addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault> {
        self.inner.write(addr, data)
    }

    fn read(&mut self, addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault> {
        self.inner.read(addr, buf)
    }

    fn write_read(
        &mut self,
        addr: I2cAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault> {
        self.inner.write_read(addr, write, read)
    }
}

/// Named envelope hiding the bare-metal DesignWare I²C + HID-over-I²C touchscreen stack (`R15`)
/// behind the 4-method [`ConsoleInput`] contract (zero dead `sync_layout` method).
pub(crate) struct X86I2cTouchInput {
    touch: I2cHidTouch<X86DesignWareI2c>,
    cursor: (u32, u32),
    last_poll_tick: u64,
    frames_this_tick: usize,
}

impl X86I2cTouchInput {
    const fn from_parts(
        touch: I2cHidTouch<X86DesignWareI2c>,
        cursor: (u32, u32),
        last_poll_tick: u64,
        frames_this_tick: usize,
    ) -> Self {
        Self {
            touch,
            cursor,
            last_poll_tick,
            frames_this_tick,
        }
    }

    fn new(touch: I2cHidTouch<X86DesignWareI2c>, width: u32, height: u32) -> Self {
        Self::from_parts(touch, (width / 2, height / 2), trap::timer_ticks(), 0)
    }
}

impl ConsoleInput for X86I2cTouchInput {
    fn next_event(&mut self) -> Option<ConsoleInputEvent> {
        let now = trap::timer_ticks();
        if now.saturating_sub(self.last_poll_tick) >= POLL_TICK_INTERVAL {
            self.last_poll_tick = now;
            self.frames_this_tick = 0;
        }
        let budget = MAX_FRAMES_PER_TICK.saturating_sub(self.frames_this_tick);
        if budget == 0 {
            return None;
        }
        let drain = self.touch.poll_drained_within(budget);
        self.frames_this_tick = self.frames_this_tick.saturating_add(drain.frames_read());
        let Some(event) = drain.event() else {
            self.frames_this_tick = MAX_FRAMES_PER_TICK;
            return None;
        };
        match event {
            TouchEvent::Tap { id, x, y } => {
                self.cursor = (x, y);
                Some(ConsoleInputEvent::TouchDown { id, x, y })
            }
            TouchEvent::Move { id, x, y } => {
                self.cursor = (x, y);
                Some(ConsoleInputEvent::TouchMoved { id, x, y })
            }
            TouchEvent::Release { id } => Some(ConsoleInputEvent::TouchUp { id }),
        }
    }

    fn cursor(&self) -> (u32, u32) {
        self.cursor
    }

    fn set_cursor(&mut self, x: u32, y: u32) {
        self.cursor = (x, y);
    }
}

/// Immutable bare-metal ACPI + PCI ECAM HID-over-I²C touchscreen discovery service (`R10`, `R14`).
pub(crate) struct X86I2cTouchDiscovery<'a> {
    phys_offset: u64,
    topology: &'a AcpiBoardTopology,
}

impl<'a> X86I2cTouchDiscovery<'a> {
    /// Code-free primary constructor.
    pub(crate) const fn new(phys_offset: u64, topology: &'a AcpiBoardTopology) -> Self {
        Self {
            phys_offset,
            topology,
        }
    }

    /// Probes ACPI-discovered (and PCI-mode LPSS fallback) DesignWare I²C hosts for a matching
    /// `PNP0C50` / `NTRG0001` touchscreen target and attaches the first initialized [`X86I2cTouchInput`].
    pub(crate) fn attach(&self, screen_width: u32, screen_height: u32) -> Option<X86I2cTouchInput> {
        if self.topology.i2c_hid_target_count() == 0 {
            return None;
        }
        let (hosts, host_count) = self.collect_hosts();
        if host_count == 0 {
            return None;
        }
        let clock = hardware_nano_clock(self.topology, self.phys_offset);

        for t_idx in 0..self.topology.i2c_hid_target_count() {
            let Some(target) = self.topology.i2c_hid_target(t_idx) else {
                continue;
            };
            let Some(addr) = I2cAddress::new(target.slave_addr()) else {
                continue;
            };
            for host in hosts[..host_count].iter().flatten() {
                if !host.matches(target.affinity()) {
                    continue;
                }
                let mmio = BoundedMmio::new(
                    HardwareMmioBus::with_phys_offset(host.mmio_phys(), self.phys_offset),
                    DESIGNWARE_MMIO_SPAN,
                );
                let mut pmcsr_slot = host.pmcsr_phys().map(|pm_phys| {
                    BoundedMmio::new(
                        HardwareMmioBus::with_phys_offset(pm_phys, self.phys_offset),
                        DESIGNWARE_MMIO_SPAN,
                    )
                });
                let pmcsr_ref: Option<&mut dyn MmioBus> =
                    pmcsr_slot.as_mut().map(|pm| pm as &mut dyn MmioBus);

                let mut dw = DesignWareI2c::new(mmio, clock);
                if dw.initialize(pmcsr_ref).is_err() {
                    continue;
                }
                let bus = X86DesignWareI2c::new(dw);
                if let Ok(touch) =
                    I2cHidTouch::initialize(bus, addr, clock, screen_width, screen_height)
                {
                    return Some(X86I2cTouchInput::new(touch, screen_width, screen_height));
                }
            }
        }
        None
    }

    fn collect_hosts(&self) -> ([Option<AcpiI2cHost>; MAX_ACPI_I2C_HOSTS], usize) {
        let mut hosts = [None; MAX_ACPI_I2C_HOSTS];
        let mut count = 0usize;

        for idx in 0..self.topology.i2c_host_count() {
            if let Some(host) = self.topology.i2c_host(idx) {
                if count < hosts.len() {
                    hosts[count] = Some(host);
                    count += 1;
                }
            }
        }

        // Complement with PCI-mode Intel Lynx Point-LP LPSS I²C controllers (`8086:9c61`/`9c62`)
        // in case firmware exposes them over PCIe ECAM or left DSDT `_CRS` dynamically zeroed.
        if let Some(mcfg) = self.topology.mcfg() {
            let bus0_span = mcfg.mmio_span().min(1024 * 1024);
            let ecam_mmio = BoundedMmio::new(
                HardwareMmioBus::with_phys_offset(mcfg.base_phys(), self.phys_offset),
                bus0_span,
            );
            let ecam = EcamConfigSpace::new(mcfg, ecam_mmio);
            let mut scanner = PciEcamScanner::new(ecam, mcfg.start_bus(), mcfg.start_bus());
            if let Ok((pci_devs, pci_count)) = scanner.find_lpss_i2c_controllers() {
                for dev in pci_devs[..pci_count].iter().flatten() {
                    let _ = scanner.wake_d0(dev.bdf());
                    let _ = scanner.enable_bus_master_mmio(dev.bdf());
                    let Some(bus_index) = dev.intel_lpss_i2c_bus_index() else {
                        continue;
                    };
                    let Some(host) = AcpiI2cHost::new(dev.bar0_phys(), None, bus_index) else {
                        continue;
                    };
                    let already_present = hosts[..count]
                        .iter()
                        .flatten()
                        .any(|existing| existing.mmio_phys() == host.mmio_phys());
                    if !already_present && count < hosts.len() {
                        hosts[count] = Some(host);
                        count += 1;
                    }
                }
            }
        }

        (hosts, count)
    }
}
