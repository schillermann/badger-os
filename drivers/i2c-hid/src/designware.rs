//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DesignWare I²C polling
//! master ([`DesignWareI2c`]) supporting Intel Haswell/Lynx Point-LP LPSS controllers (`INT33C2` /
//! `INT33C3` / `8086:9c61`–`9c62`) with zero DMA (`R3`, `R8`, `R14`).

#![forbid(unsafe_code)]

use badger_x86_64::{MmioBus, NanoClock};

use crate::i2c::{Deadline, I2cAddress, I2cBus, I2cFault};

/// Standard 4 KiB MMIO aperture covering DesignWare I²C (`0x000..0x100`) and Intel LPSS private
/// registers (`0x800..0x8FF`).
pub const DESIGNWARE_MMIO_SPAN: usize = 0x1000;
/// Synopsys DesignWare APB I²C component type signature (`"DW\x01\x40"`).
pub const DESIGNWARE_COMP_TYPE: u32 = 0x4457_0140;

// Synopsys DesignWare I²C MMIO register offsets.
const REG_IC_CON: usize = 0x00;
const REG_IC_TAR: usize = 0x04;
const REG_IC_DATA_CMD: usize = 0x10;
const REG_IC_FS_SCL_HCNT: usize = 0x1C;
const REG_IC_FS_SCL_LCNT: usize = 0x20;
const REG_IC_INTR_MASK: usize = 0x30;
const REG_IC_RAW_INTR_STAT: usize = 0x34;
const REG_IC_CLR_INTR: usize = 0x40;
const REG_IC_CLR_TX_ABRT: usize = 0x54;
const REG_IC_ENABLE: usize = 0x6C;
const REG_IC_STATUS: usize = 0x70;
const REG_IC_SDA_HOLD: usize = 0x7C;
const REG_IC_TX_ABRT_SOURCE: usize = 0x80;
const REG_IC_ENABLE_STATUS: usize = 0x9C;
const REG_IC_COMP_TYPE: usize = 0xFC;

// Intel Haswell/Lynx Point-LP LPSS private register offsets (inside the same 4 KiB BAR0).
const REG_LPSS_PRV_CLOCK_PARAMS: usize = 0x800;
const REG_LPSS_PRV_RESETS: usize = 0x804;
/// PCI / ACPI BAR1 Vendor/Device ID offset (`0x00`).
const LPSS_PCI_ID_OFFSET: usize = 0x00;
/// PCI / ACPI BAR1 Command/Status offset (`0x04`).
const LPSS_PCI_CMD_OFFSET: usize = 0x04;
/// PCI / ACPI BAR1 `PMCSR` offset (`D3hot -> D0` power-state bits `[1:0]`).
pub const LPSS_PMCSR_OFFSET: usize = 0x84;
/// Unmapped / floating 32-bit MMIO read sentinel.
const MMIO_FLOATING: u32 = 0xFFFF_FFFF;
/// Intel PCI Vendor ID (`0x8086`).
const INTEL_VENDOR_ID: u32 = 0x8086;
/// PCI Command bit 1: Memory Space Enable.
const PCI_CMD_MEMORY_SPACE: u32 = 1 << 1;
/// PCI `PMCSR` power-state field bits `[1:0]` (`0b00` = D0, `0b11` = D3hot).
const PMCSR_STATE_MASK: u32 = 0x3;
/// Haswell LPSS `PRV_RESETS` host + IDMA reset release bits `[1:0]`.
const LPSS_RESET_RELEASE: u32 = 0x3;
/// Haswell LPSS `PRV_CLOCK_PARAMS` functional clock enable bit 0 (`LPSS_CLK_GATE`).
const LPSS_CLK_EN: u32 = 0x1;

// `IC_CON`: Master (bit 0) | Fast 400 kHz (bits 2:1 = 0b10) | Restart (bit 5) | Slave Disable (bit 6).
const IC_CON_MASTER_FAST_400KHZ: u32 = (1 << 0) | (0b10 << 1) | (1 << 5) | (1 << 6);

// `IC_DATA_CMD` flags.
const DATA_CMD_READ: u32 = 1 << 8;
const DATA_CMD_STOP: u32 = 1 << 9;
const DATA_CMD_RESTART: u32 = 1 << 10;

// `IC_STATUS` flags.
const STATUS_ACTIVITY: u32 = 1 << 0;
const STATUS_TFNF: u32 = 1 << 1;
const STATUS_TFE: u32 = 1 << 2;
const STATUS_RFNE: u32 = 1 << 3;

// `IC_RAW_INTR_STAT` & `IC_TX_ABRT_SOURCE` flags.
const INTR_TX_ABRT: u32 = 1 << 6;
const ABRT_ARB_LOST: u32 = 1 << 12;

// Safe 100 MHz Haswell LPSS Fast-Mode (400 kHz) timing matching Surface Pro 3 ACPI `FMCN`
// (`HCNT = 0x48`, `LCNT = 0xA0`, `SDA_HOLD = 0x09`). Replaced only when firmware left registers
// zeroed or at Synopsys silicon reset defaults (`6` / `13` / `1`).
const DEFAULT_FS_SCL_HCNT: u32 = 72;
const DEFAULT_FS_SCL_LCNT: u32 = 160;
const DEFAULT_SDA_HOLD: u32 = 9;
const RESET_FS_SCL_HCNT: u32 = 6;
const RESET_FS_SCL_LCNT: u32 = 13;
const RESET_SDA_HOLD: u32 = 1;

/// PCI Power Management D3hot -> D0 recovery settle time (`10 ms`).
const LPSS_D0_SETTLE_NS: u64 = 10_000_000;
/// Bounded wait for `IC_COMP_TYPE` after releasing LPSS private resets (`5 ms`).
const COMP_TYPE_POLL_NS: u64 = 5_000_000;
/// Bounded per-step hardware poll deadline (`20 ms`).
const POLL_TIMEOUT_NS: u64 = 20_000_000;
/// Maximum in-flight read commands kept pipelined so 16-entry RX FIFOs never overflow.
const MAX_RX_IN_FLIGHT: usize = 8;

/// Pure safe polling Synopsys DesignWare I²C master controller over [`MmioBus`] (`R3`, `R14`).
pub struct DesignWareI2c<'a, M> {
    mmio: M,
    clock: &'a dyn NanoClock,
}

impl<'a, M> DesignWareI2c<'a, M> {
    /// Code-free primary constructor binding confined controller `mmio` and monotonic `clock`.
    #[must_use]
    pub const fn new(mmio: M, clock: &'a dyn NanoClock) -> Self {
        Self { mmio, clock }
    }
}

impl<M: MmioBus> DesignWareI2c<'_, M> {
    /// Wakes an optional Haswell LPSS `PMCSR` window from `D3hot` to `D0`, ensures PCI Memory Space
    /// is enabled, releases LPSS private resets & ungates the functional clock (`0x804` / `0x800`),
    /// verifies `IC_COMP_TYPE == 0x4457_0140`, replaces zero/reset-default SCL timings while
    /// preserving valid firmware values, and configures 400 kHz polling Master mode.
    pub fn initialize(&mut self, pmcsr_mmio: Option<&mut dyn MmioBus>) -> Result<(), I2cFault> {
        if let Some(pm) = pmcsr_mmio {
            self.wake_lpss_bar1(pm);
        }
        // Release Haswell LPSS private resets (`0x804`) and ungate the functional clock (`0x800`)
        // unconditionally, even when `IC_COMP_TYPE` is already readable over APB.
        self.set_lpss_bits(REG_LPSS_PRV_RESETS, LPSS_RESET_RELEASE);
        self.set_lpss_bits(REG_LPSS_PRV_CLOCK_PARAMS, LPSS_CLK_EN);
        self.wait_comp_type()?;

        self.set_enabled(false)?;
        self.mmio.write_u32(REG_IC_INTR_MASK, 0)?;
        self.configure_fast_timing()?;
        self.mmio.write_u32(REG_IC_CON, IC_CON_MASTER_FAST_400KHZ)?;
        let _ = self.mmio.read_u32(REG_IC_CLR_INTR)?;
        Ok(())
    }

    fn wake_lpss_bar1(&self, pm: &mut dyn MmioBus) {
        let Ok(vid_did) = pm.read_u32(LPSS_PCI_ID_OFFSET) else {
            return;
        };
        if (vid_did & 0xFFFF) != INTEL_VENDOR_ID {
            return;
        }
        if let Ok(pmcsr) = pm.read_u32(LPSS_PMCSR_OFFSET) {
            if pmcsr != MMIO_FLOATING && (pmcsr & PMCSR_STATE_MASK) != 0 {
                let _ = pm.write_u32(LPSS_PMCSR_OFFSET, pmcsr & !PMCSR_STATE_MASK);
                let _ = pm.read_u32(LPSS_PMCSR_OFFSET);
                Deadline::wait(self.clock, LPSS_D0_SETTLE_NS);
            }
        }
        if let Ok(cmd) = pm.read_u32(LPSS_PCI_CMD_OFFSET) {
            if (cmd & PCI_CMD_MEMORY_SPACE) == 0 {
                let _ = pm.write_u32(LPSS_PCI_CMD_OFFSET, (cmd & 0xFFFF) | PCI_CMD_MEMORY_SPACE);
                let _ = pm.read_u32(LPSS_PCI_CMD_OFFSET);
            }
        }
    }

    fn set_lpss_bits(&mut self, offset: usize, mask: u32) {
        let Ok(val) = self.mmio.read_u32(offset) else {
            return;
        };
        if val != MMIO_FLOATING && (val & mask) != mask {
            let _ = self.mmio.write_u32(offset, val | mask);
            let _ = self.mmio.read_u32(offset);
        }
    }

    fn configure_fast_timing(&mut self) -> Result<(), I2cFault> {
        let hcnt = self.mmio.read_u32(REG_IC_FS_SCL_HCNT)?;
        let lcnt = self.mmio.read_u32(REG_IC_FS_SCL_LCNT)?;
        if hcnt <= RESET_FS_SCL_HCNT || lcnt <= RESET_FS_SCL_LCNT {
            self.mmio
                .write_u32(REG_IC_FS_SCL_HCNT, DEFAULT_FS_SCL_HCNT)?;
            self.mmio
                .write_u32(REG_IC_FS_SCL_LCNT, DEFAULT_FS_SCL_LCNT)?;
        }
        let sda_hold = self.mmio.read_u32(REG_IC_SDA_HOLD)?;
        if sda_hold <= RESET_SDA_HOLD {
            self.mmio.write_u32(REG_IC_SDA_HOLD, DEFAULT_SDA_HOLD)?;
        }
        Ok(())
    }

    fn wait_comp_type(&self) -> Result<(), I2cFault> {
        let deadline = Deadline::start(self.clock, COMP_TYPE_POLL_NS);
        loop {
            if self.mmio.read_u32(REG_IC_COMP_TYPE)? == DESIGNWARE_COMP_TYPE {
                return Ok(());
            }
            if deadline.is_expired() {
                return Err(I2cFault::ControllerNotFound);
            }
        }
    }

    fn set_enabled(&mut self, enable: bool) -> Result<(), I2cFault> {
        let want = u32::from(enable);
        self.mmio.write_u32(REG_IC_ENABLE, want)?;
        let deadline = Deadline::start(self.clock, POLL_TIMEOUT_NS);
        loop {
            if (self.mmio.read_u32(REG_IC_ENABLE_STATUS)? & 1) == want {
                return Ok(());
            }
            if deadline.is_expired() {
                return Err(I2cFault::Timeout);
            }
        }
    }

    fn check_abort(&self) -> Result<(), I2cFault> {
        if (self.mmio.read_u32(REG_IC_RAW_INTR_STAT)? & INTR_TX_ABRT) == 0 {
            return Ok(());
        }
        let source = self.mmio.read_u32(REG_IC_TX_ABRT_SOURCE)?;
        // Reading `IC_CLR_TX_ABRT` unfreezes the DesignWare TX FIFO after any NACK/abort.
        let _ = self.mmio.read_u32(REG_IC_CLR_TX_ABRT)?;
        if (source & ABRT_ARB_LOST) != 0 {
            Err(I2cFault::ArbitrationLost)
        } else {
            Err(I2cFault::Nack)
        }
    }

    fn wait_tx_space(&self) -> Result<(), I2cFault> {
        let deadline = Deadline::start(self.clock, POLL_TIMEOUT_NS);
        loop {
            self.check_abort()?;
            if (self.mmio.read_u32(REG_IC_STATUS)? & STATUS_TFNF) != 0 {
                return Ok(());
            }
            if deadline.is_expired() {
                return Err(I2cFault::Timeout);
            }
        }
    }

    fn wait_idle(&self) -> Result<(), I2cFault> {
        let deadline = Deadline::start(self.clock, POLL_TIMEOUT_NS);
        loop {
            self.check_abort()?;
            let status = self.mmio.read_u32(REG_IC_STATUS)?;
            if (status & STATUS_TFE) != 0 && (status & STATUS_ACTIVITY) == 0 {
                return Ok(());
            }
            if deadline.is_expired() {
                return Err(I2cFault::Timeout);
            }
        }
    }

    fn exec_transfer(
        &mut self,
        addr: I2cAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault> {
        if write.is_empty() && read.is_empty() {
            return Ok(());
        }
        self.set_enabled(false)?;
        self.mmio.write_u32(REG_IC_TAR, u32::from(addr.raw()))?;
        let _ = self.mmio.read_u32(REG_IC_CLR_INTR)?;
        self.set_enabled(true)?;

        let result = self.run_fifo_io(write, read);
        let _ = self.set_enabled(false);
        result
    }

    fn run_fifo_io(&mut self, write: &[u8], read: &mut [u8]) -> Result<(), I2cFault> {
        for (idx, &byte) in write.iter().enumerate() {
            self.wait_tx_space()?;
            let mut cmd = u32::from(byte);
            if read.is_empty() && idx + 1 == write.len() {
                cmd |= DATA_CMD_STOP;
            }
            self.mmio.write_u32(REG_IC_DATA_CMD, cmd)?;
        }

        if !read.is_empty() {
            let mut queued = 0usize;
            let mut received = 0usize;
            let mut rx_deadline = Deadline::start(self.clock, POLL_TIMEOUT_NS);
            while received < read.len() {
                self.check_abort()?;

                let status = self.mmio.read_u32(REG_IC_STATUS)?;
                if queued < read.len()
                    && (queued - received) < MAX_RX_IN_FLIGHT
                    && (status & STATUS_TFNF) != 0
                {
                    let mut cmd = DATA_CMD_READ;
                    if queued == 0 && !write.is_empty() {
                        cmd |= DATA_CMD_RESTART;
                    }
                    if queued + 1 == read.len() {
                        cmd |= DATA_CMD_STOP;
                    }
                    self.mmio.write_u32(REG_IC_DATA_CMD, cmd)?;
                    queued += 1;
                    continue;
                }

                if (status & STATUS_RFNE) != 0 {
                    read[received] = (self.mmio.read_u32(REG_IC_DATA_CMD)? & 0xFF) as u8;
                    received += 1;
                    rx_deadline = Deadline::start(self.clock, POLL_TIMEOUT_NS);
                    continue;
                }

                if rx_deadline.is_expired() {
                    return Err(I2cFault::Timeout);
                }
            }
        }

        self.wait_idle()
    }
}

impl<M: MmioBus> I2cBus for DesignWareI2c<'_, M> {
    fn write(&mut self, addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault> {
        self.exec_transfer(addr, data, &mut [])
    }

    fn read(&mut self, addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault> {
        self.exec_transfer(addr, &[], buf)
    }

    fn write_read(
        &mut self,
        addr: I2cAddress,
        write: &[u8],
        read: &mut [u8],
    ) -> Result<(), I2cFault> {
        self.exec_transfer(addr, write, read)
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use badger_x86_64::{BusFault, FakeMmioBus, FakeNanoClock};

    use super::*;

    /// Deterministic fake DesignWare I²C MMIO register bank modelling enable status, FIFO
    /// write/read pipelining, `IC_SDA_HOLD` preservation, and `TX_ABRT` recovery on NACK.
    struct FakeDesignWareMmio {
        regs: [Cell<u32>; 1024],
        rx_data: [u8; 32],
        rx_len: usize,
        rx_pos: Cell<usize>,
        tx_log: [Cell<u32>; 32],
        tx_count: Cell<usize>,
        nack_next: Cell<bool>,
        cleared_tx_abrt: Cell<bool>,
    }

    impl FakeDesignWareMmio {
        fn new(in_reset: bool) -> Self {
            let regs = [const { Cell::new(0) }; 1024];
            if !in_reset {
                regs[REG_IC_COMP_TYPE / 4].set(DESIGNWARE_COMP_TYPE);
            }
            regs[REG_IC_SDA_HOLD / 4].set(0x1E);
            regs[REG_IC_FS_SCL_HCNT / 4].set(0x55);
            regs[REG_IC_FS_SCL_LCNT / 4].set(0x88);
            Self {
                regs,
                rx_data: [0; 32],
                rx_len: 0,
                rx_pos: Cell::new(0),
                tx_log: [const { Cell::new(0) }; 32],
                tx_count: Cell::new(0),
                nack_next: Cell::new(false),
                cleared_tx_abrt: Cell::new(false),
            }
        }

        fn load_rx(&mut self, data: &[u8]) {
            self.rx_data[..data.len()].copy_from_slice(data);
            self.rx_len = data.len();
            self.rx_pos.set(0);
        }
    }

    impl MmioBus for FakeDesignWareMmio {
        fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
            match offset {
                REG_IC_STATUS => {
                    let mut st = STATUS_TFNF | STATUS_TFE;
                    if self.rx_pos.get() < self.rx_len {
                        st |= STATUS_RFNE;
                    }
                    Ok(st)
                }
                REG_IC_DATA_CMD => {
                    let pos = self.rx_pos.get();
                    if pos < self.rx_len {
                        self.rx_pos.set(pos + 1);
                        Ok(u32::from(self.rx_data[pos]))
                    } else {
                        Ok(0)
                    }
                }
                REG_IC_CLR_TX_ABRT => {
                    self.cleared_tx_abrt.set(true);
                    self.regs[REG_IC_RAW_INTR_STAT / 4].set(0);
                    Ok(0)
                }
                REG_IC_CLR_INTR => {
                    self.regs[REG_IC_RAW_INTR_STAT / 4].set(0);
                    Ok(0)
                }
                _ if offset < DESIGNWARE_MMIO_SPAN && (offset & 3) == 0 => {
                    Ok(self.regs[offset / 4].get())
                }
                _ => Err(BusFault::OutOfRange),
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
            match offset {
                REG_LPSS_PRV_RESETS => {
                    self.regs[offset / 4].set(value);
                    if (value & 0x3) == 0x3 {
                        self.regs[REG_IC_COMP_TYPE / 4].set(DESIGNWARE_COMP_TYPE);
                    }
                    Ok(())
                }
                REG_IC_ENABLE => {
                    self.regs[REG_IC_ENABLE / 4].set(value & 1);
                    self.regs[REG_IC_ENABLE_STATUS / 4].set(value & 1);
                    Ok(())
                }
                REG_IC_DATA_CMD => {
                    let count = self.tx_count.get();
                    if count < self.tx_log.len() {
                        self.tx_log[count].set(value);
                        self.tx_count.set(count + 1);
                    }
                    if self.nack_next.get() {
                        self.regs[REG_IC_RAW_INTR_STAT / 4].set(INTR_TX_ABRT);
                        self.regs[REG_IC_TX_ABRT_SOURCE / 4].set(1 << 0); // 7B_ADDR_NOACK
                    }
                    Ok(())
                }
                _ if offset < DESIGNWARE_MMIO_SPAN && (offset & 3) == 0 => {
                    self.regs[offset / 4].set(value);
                    Ok(())
                }
                _ => Err(BusFault::OutOfRange),
            }
        }

        fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
            let lo = u64::from(self.read_u32(offset)?);
            let hi = u64::from(self.read_u32(offset + 4)?);
            Ok(lo | (hi << 32))
        }

        fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
            self.write_u32(offset, value as u32)?;
            self.write_u32(offset + 4, (value >> 32) as u32)
        }
    }

    #[test]
    fn designware_wakes_d3hot_releases_lpss_reset_preserves_sda_hold_and_transfers() {
        let clock = FakeNanoClock::stepping(0, 1_000);
        let mut pmcsr = FakeMmioBus::<64>::new();
        pmcsr.write_u32(LPSS_PCI_ID_OFFSET, 0x9C62_8086).unwrap();
        pmcsr.write_u32(LPSS_PMCSR_OFFSET, 0x0008_0003).unwrap();

        let mut mmio = FakeDesignWareMmio::new(true);
        mmio.load_rx(&[0x1E, 0x00, 0x00, 0x01]);
        let mut i2c = DesignWareI2c::new(mmio, &clock);
        i2c.initialize(Some(&mut pmcsr)).unwrap();

        assert_eq!(pmcsr.read_u32(LPSS_PMCSR_OFFSET).unwrap() & 0x3, 0);
        // Preserved firmware SDA_HOLD & SCL counts instead of clobbering.
        assert_eq!(i2c.mmio.regs[REG_IC_SDA_HOLD / 4].get(), 0x1E);
        assert_eq!(i2c.mmio.regs[REG_IC_FS_SCL_HCNT / 4].get(), 0x55);

        let addr = I2cAddress::new(0x07).unwrap();
        let mut rx = [0u8; 4];
        i2c.write_read(addr, &[0x01, 0x00], &mut rx).unwrap();
        assert_eq!(rx, [0x1E, 0x00, 0x00, 0x01]);
        // First read command carries RESTART, last carries STOP.
        assert_eq!(i2c.mmio.tx_log[0].get(), 0x01);
        assert_eq!(i2c.mmio.tx_log[1].get(), 0x00);
        assert_eq!(i2c.mmio.tx_log[2].get(), DATA_CMD_READ | DATA_CMD_RESTART);
        assert_eq!(i2c.mmio.tx_log[5].get(), DATA_CMD_READ | DATA_CMD_STOP);
    }

    #[test]
    fn designware_clears_tx_abrt_on_nack_so_fifo_never_freezes() {
        let clock = FakeNanoClock::stepping(0, 1_000);
        let mmio = FakeDesignWareMmio::new(false);
        mmio.nack_next.set(true);
        let mut i2c = DesignWareI2c::new(mmio, &clock);
        i2c.initialize(None).unwrap();

        let addr = I2cAddress::new(0x07).unwrap();
        let mut buf = [0u8; 4];
        assert_eq!(i2c.read(addr, &mut buf), Err(I2cFault::Nack));
        assert!(i2c.mmio.cleared_tx_abrt.get());
    }

    #[test]
    fn designware_ungates_clock_replaces_silicon_reset_timings_and_enables_bar1_mse() {
        let clock = FakeNanoClock::stepping(0, 100_000);
        let mut pmcsr = FakeMmioBus::<64>::new();
        // Intel Lynx Point-LP I2C1 BAR1 mirror: VID/DID = 8086:9c62, PCI CMD = 0, PMCSR = D3hot.
        pmcsr.write_u32(LPSS_PCI_ID_OFFSET, 0x9C62_8086).unwrap();
        pmcsr.write_u32(LPSS_PCI_CMD_OFFSET, 0x0000_0000).unwrap();
        pmcsr.write_u32(LPSS_PMCSR_OFFSET, 0x0008_0003).unwrap();

        // IC_COMP_TYPE is already readable over APB, while LPSS functional clock (`0x800`) is
        // still gated off (`0`) and DesignWare timing regs sit at silicon reset defaults (`6/13/1`).
        let mmio = FakeDesignWareMmio::new(false);
        mmio.regs[REG_LPSS_PRV_CLOCK_PARAMS / 4].set(0);
        mmio.regs[REG_IC_FS_SCL_HCNT / 4].set(6);
        mmio.regs[REG_IC_FS_SCL_LCNT / 4].set(13);
        mmio.regs[REG_IC_SDA_HOLD / 4].set(1);

        let mut i2c = DesignWareI2c::new(mmio, &clock);
        i2c.initialize(Some(&mut pmcsr)).unwrap();

        assert_eq!(pmcsr.read_u32(LPSS_PMCSR_OFFSET).unwrap() & 0x3, 0);
        assert_ne!(
            pmcsr.read_u32(LPSS_PCI_CMD_OFFSET).unwrap() & PCI_CMD_MEMORY_SPACE,
            0
        );
        assert_eq!(i2c.mmio.regs[REG_LPSS_PRV_RESETS / 4].get() & 0x3, 0x3);
        assert_eq!(i2c.mmio.regs[REG_LPSS_PRV_CLOCK_PARAMS / 4].get() & 0x1, 1);
        assert_eq!(
            i2c.mmio.regs[REG_IC_FS_SCL_HCNT / 4].get(),
            DEFAULT_FS_SCL_HCNT
        );
        assert_eq!(
            i2c.mmio.regs[REG_IC_FS_SCL_LCNT / 4].get(),
            DEFAULT_FS_SCL_LCNT
        );
        assert_eq!(i2c.mmio.regs[REG_IC_SDA_HOLD / 4].get(), DEFAULT_SDA_HOLD);
    }
}
