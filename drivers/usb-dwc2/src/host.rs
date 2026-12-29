//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DWC2 Host-Mode PIO engine
//! over [`RpiMmioBus`] and [`Dwc2Clock`].

use core::fmt;

use badger_rpi::RpiMmioBus;
use badger_usb_xhci::UsbSetupPacket;

use crate::regs::{
    bits, reg, Dwc2EpType, Dwc2Pid, Dwc2PortStatus, Dwc2Speed, DWC2_SNPSID_PREFIX,
    DWC2_SNPSID_PREFIX_MASK,
};

/// Monotonic microsecond delay contract for DWC2 reset & USB port-reset timing.
pub trait Dwc2Clock {
    /// Blocks for at least `us` microseconds.
    fn delay_us(&mut self, us: u32);
}

/// Deterministic zero-cost fake [`Dwc2Clock`] for host unit tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeDwc2Clock {
    elapsed_us: u64,
}

impl FakeDwc2Clock {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self { elapsed_us: 0 }
    }

    /// Total simulated delay in microseconds.
    #[must_use]
    pub const fn elapsed_us(&self) -> u64 {
        self.elapsed_us
    }
}

impl Dwc2Clock for FakeDwc2Clock {
    fn delay_us(&mut self, us: u32) {
        self.elapsed_us = self.elapsed_us.saturating_add(u64::from(us));
    }
}

/// Typed failure returned by DWC2 host operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dwc2Fault {
    /// Unexpected `GSNPSID` register value (not a Synopsys DWC2 OTG core).
    UnexpectedCoreId(u32),
    /// Core soft reset or FIFO flush did not complete within the poll budget.
    ResetTimeout,
    /// No USB device is attached to the Pi Zero Micro-USB OTG root port.
    NoDeviceConnected,
    /// Root port did not enable after the 50 ms USB port reset.
    PortEnableTimeout,
    /// USB device returned a STALL handshake.
    Stall,
    /// USB transaction error (CRC, babble, data toggle, or overrun).
    TransactionError(u32),
    /// Host channel transfer did not halt within the spin budget.
    TransferTimeout,
}

impl fmt::Display for Dwc2Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedCoreId(id) => write!(f, "unexpected DWC2 GSNPSID {id:#010x}"),
            Self::ResetTimeout => f.write_str("DWC2 core soft-reset timed out"),
            Self::NoDeviceConnected => f.write_str("no USB device connected on DWC2 root port"),
            Self::PortEnableTimeout => f.write_str("DWC2 root port did not enable after reset"),
            Self::Stall => f.write_str("USB device returned STALL"),
            Self::TransactionError(flags) => {
                write!(f, "DWC2 USB transaction error (HCINT={flags:#010x})")
            }
            Self::TransferTimeout => f.write_str("DWC2 channel transfer timed out"),
        }
    }
}

/// Channel-transfer outcome for one USB packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PacketResult {
    /// Transfer completed (`bytes` received for IN, or `0` for OUT/SETUP).
    Completed(usize),
    /// Device responded with NAK (retry later on interrupt endpoints).
    Nak,
}

/// Hardware-blind Synopsys DWC2 USB Host controller operating in PIO/Slave FIFO mode.
pub struct Dwc2Host<B, C> {
    bus: B,
    clock: C,
    poll_budget: u32,
}

impl<B, C> Dwc2Host<B, C> {
    /// Code-free primary constructor binding `bus`, `clock`, and per-transfer spin `poll_budget`.
    #[must_use]
    pub const fn new(bus: B, clock: C, poll_budget: u32) -> Self {
        Self {
            bus,
            clock,
            poll_budget,
        }
    }

    /// Shared reference to the underlying MMIO bus.
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    /// Mutable reference to the underlying MMIO bus.
    pub fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Shared reference to the underlying delay clock.
    #[must_use]
    pub const fn clock(&self) -> &C {
        &self.clock
    }
}

impl<B: RpiMmioBus, C: Dwc2Clock> Dwc2Host<B, C> {
    /// Resets the DWC2 core, forces Host Mode in PIO/Slave FIFO mode, sizes the RX/TX FIFOs,
    /// and powers on the root port.
    pub fn init_host(&mut self) -> Result<u32, Dwc2Fault> {
        let snpsid = self.bus.read_u32(reg::GSNPSID);
        if (snpsid & DWC2_SNPSID_PREFIX_MASK) != DWC2_SNPSID_PREFIX {
            return Err(Dwc2Fault::UnexpectedCoreId(snpsid));
        }

        // Disable global interrupts & DMA (pure PIO/Slave FIFO mode for zero cache issues).
        let ahb =
            self.bus.read_u32(reg::GAHBCFG) & !(bits::GAHBCFG_GLBLINTRMSK | bits::GAHBCFG_DMAEN);
        self.bus.write_u32(reg::GAHBCFG, ahb);

        // Select internal UTMI+ 8-bit PHY and force Host Mode.
        let mut usbcfg = self.bus.read_u32(reg::GUSBCFG);
        usbcfg &=
            !(bits::GUSBCFG_ULPI_UTMI_SEL | bits::GUSBCFG_PHYIF | bits::GUSBCFG_FORCE_DEV_MODE);
        usbcfg |= bits::GUSBCFG_FORCE_HOST_MODE;
        self.bus.write_u32(reg::GUSBCFG, usbcfg);
        self.clock.delay_us(25_000);

        // Core soft reset.
        self.wait_grstctl_bit(bits::GRSTCTL_AHBIDLE, true)?;
        self.bus.write_u32(reg::GRSTCTL, bits::GRSTCTL_CSRST);
        self.wait_grstctl_bit(bits::GRSTCTL_CSRST, false)?;
        self.clock.delay_us(10_000);

        // Configure 48 MHz FS/LS PHY clock.
        self.bus.write_u32(reg::HCFG, bits::HCFG_FSLSPCLKSEL_48MHZ);

        // Partition BCM2835 internal FIFO RAM (4096 32-bit words):
        // RX = 1024 words, NP-TX = 512 words @ 1024, P-TX = 512 words @ 1536.
        self.bus.write_u32(reg::GRXFSIZ, 1024);
        self.bus.write_u32(reg::GNPTXFSIZ, (512 << 16) | 1024);
        self.bus.write_u32(reg::HPTXFSIZ, (512 << 16) | 1536);

        // Flush all TX and RX FIFOs.
        self.bus.write_u32(
            reg::GRSTCTL,
            bits::GRSTCTL_TXFFLSH | bits::GRSTCTL_TXFNUM_ALL,
        );
        self.wait_grstctl_bit(bits::GRSTCTL_TXFFLSH, false)?;
        self.bus.write_u32(reg::GRSTCTL, bits::GRSTCTL_RXFFLSH);
        self.wait_grstctl_bit(bits::GRSTCTL_RXFFLSH, false)?;

        // Clear pending core interrupts and enable root port power.
        self.bus.write_u32(reg::GINTSTS, 0xFFFF_FFFF);
        let hprt = Dwc2PortStatus::from_raw(self.bus.read_u32(reg::HPRT));
        self.bus
            .write_u32(reg::HPRT, hprt.rmw_base() | bits::HPRT_PRTPWR);
        self.clock.delay_us(50_000);

        Ok(snpsid)
    }

    /// Reads the current root-port status snapshot.
    #[must_use]
    pub fn port_status(&self) -> Dwc2PortStatus {
        Dwc2PortStatus::from_raw(self.bus.read_u32(reg::HPRT))
    }

    /// Resets the root port for 50 ms and returns the attached device's negotiated [`Dwc2Speed`].
    pub fn reset_root_port(&mut self) -> Result<Dwc2Speed, Dwc2Fault> {
        let status = self.port_status();
        if !status.is_connected() {
            return Err(Dwc2Fault::NoDeviceConnected);
        }

        // Assert USB Port Reset for 50 ms (USB 2.0 spec >= 50 ms for root hub).
        self.bus.write_u32(
            reg::HPRT,
            status.rmw_base() | bits::HPRT_PRTPWR | bits::HPRT_PRTRST,
        );
        self.clock.delay_us(50_000);

        let after = self.port_status();
        self.bus.write_u32(
            reg::HPRT,
            (after.rmw_base() | bits::HPRT_PRTPWR) & !bits::HPRT_PRTRST,
        );
        self.clock.delay_us(20_000);

        for _ in 0..self.poll_budget {
            let st = self.port_status();
            if st.is_enabled() {
                return Ok(st.speed());
            }
            self.clock.delay_us(100);
        }
        Err(Dwc2Fault::PortEnableTimeout)
    }

    /// Executes a full 3-stage USB Control-IN transfer (`SETUP` → `DATA IN` → `STATUS OUT`).
    pub fn control_in(
        &mut self,
        dev_addr: u8,
        speed: Dwc2Speed,
        mps: u16,
        setup: UsbSetupPacket,
        out_buf: &mut [u8],
    ) -> Result<usize, Dwc2Fault> {
        let setup_bytes = setup.as_u64_le().to_le_bytes();
        self.transfer_out_retry(
            0,
            dev_addr,
            speed,
            0,
            Dwc2EpType::Control,
            mps,
            Dwc2Pid::Setup,
            &setup_bytes,
        )?;

        let mut received = 0usize;
        let mut pid = Dwc2Pid::Data1;
        let max_pkt = usize::from(mps.max(8));
        while received < out_buf.len() {
            let chunk_len = (out_buf.len() - received).min(max_pkt);
            let got = self.transfer_in_retry(
                0,
                dev_addr,
                speed,
                0,
                Dwc2EpType::Control,
                mps,
                pid,
                &mut out_buf[received..received + chunk_len],
            )?;
            received += got;
            pid = pid.toggle();
            if got < chunk_len {
                break;
            }
        }

        // Status stage: zero-length OUT with DATA1.
        self.transfer_out_retry(
            0,
            dev_addr,
            speed,
            0,
            Dwc2EpType::Control,
            mps,
            Dwc2Pid::Data1,
            &[],
        )?;
        Ok(received)
    }

    /// Executes a 2-stage USB Control-OUT transfer with no data phase (`SETUP` → `STATUS IN`).
    pub fn control_no_data(
        &mut self,
        dev_addr: u8,
        speed: Dwc2Speed,
        mps: u16,
        setup: UsbSetupPacket,
    ) -> Result<(), Dwc2Fault> {
        let setup_bytes = setup.as_u64_le().to_le_bytes();
        self.transfer_out_retry(
            0,
            dev_addr,
            speed,
            0,
            Dwc2EpType::Control,
            mps,
            Dwc2Pid::Setup,
            &setup_bytes,
        )?;
        let mut status_buf = [0u8; 0];
        let _ = self.transfer_in_retry(
            0,
            dev_addr,
            speed,
            0,
            Dwc2EpType::Control,
            mps,
            Dwc2Pid::Data1,
            &mut status_buf,
        )?;
        Ok(())
    }

    /// Performs a single Interrupt-IN poll on channel `1` for an HID endpoint.
    /// Returns `Ok(Some(bytes))` when a new report arrived (and toggles `*pid`),
    /// `Ok(None)` when the device NAKed (no new report yet), or `Err` on stall/error.
    pub fn interrupt_in(
        &mut self,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        mps: u16,
        pid: &mut Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<Option<usize>, Dwc2Fault> {
        match self.transfer_in_once(
            1,
            dev_addr,
            speed,
            ep_num,
            Dwc2EpType::Interrupt,
            mps,
            *pid,
            out_buf,
        )? {
            PacketResult::Completed(n) => {
                *pid = pid.toggle();
                Ok(Some(n))
            }
            PacketResult::Nak => Ok(None),
        }
    }

    fn wait_grstctl_bit(&mut self, mask: u32, expect_set: bool) -> Result<(), Dwc2Fault> {
        for _ in 0..self.poll_budget {
            let set = (self.bus.read_u32(reg::GRSTCTL) & mask) != 0;
            if set == expect_set {
                return Ok(());
            }
            self.clock.delay_us(10);
        }
        Err(Dwc2Fault::ResetTimeout)
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_out_retry(
        &mut self,
        ch: usize,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        ep_type: Dwc2EpType,
        mps: u16,
        pid: Dwc2Pid,
        data: &[u8],
    ) -> Result<(), Dwc2Fault> {
        for _ in 0..32 {
            match self.transfer_out_once(ch, dev_addr, speed, ep_num, ep_type, mps, pid, data)? {
                PacketResult::Completed(_) => return Ok(()),
                PacketResult::Nak => self.clock.delay_us(1_000),
            }
        }
        Err(Dwc2Fault::TransferTimeout)
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_in_retry(
        &mut self,
        ch: usize,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        ep_type: Dwc2EpType,
        mps: u16,
        pid: Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<usize, Dwc2Fault> {
        for _ in 0..32 {
            match self.transfer_in_once(ch, dev_addr, speed, ep_num, ep_type, mps, pid, out_buf)? {
                PacketResult::Completed(n) => return Ok(n),
                PacketResult::Nak => self.clock.delay_us(1_000),
            }
        }
        Err(Dwc2Fault::TransferTimeout)
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_out_once(
        &mut self,
        ch: usize,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        ep_type: Dwc2EpType,
        mps: u16,
        pid: Dwc2Pid,
        data: &[u8],
    ) -> Result<PacketResult, Dwc2Fault> {
        self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
        self.bus.write_u32(reg::hc(ch, reg::HCSPLT), 0);

        let hctsiz = (data.len() as u32 & bits::HCTSIZ_XFERSIZE_MASK)
            | (1u32 << bits::HCTSIZ_PKTCNT_SHIFT)
            | ((pid as u32) << bits::HCTSIZ_PID_SHIFT);
        self.bus.write_u32(reg::hc(ch, reg::HCTSIZ), hctsiz);

        let hcchar = self.encode_hcchar(dev_addr, speed, ep_num, false, ep_type, mps);
        self.bus.write_u32(reg::hc(ch, reg::HCCHAR), hcchar);

        // Push 32-bit little-endian words into the channel PIO TX FIFO.
        let fifo = reg::dfifo(ch);
        let mut idx = 0usize;
        while idx < data.len() {
            let mut word = [0u8; 4];
            let take = (data.len() - idx).min(4);
            word[..take].copy_from_slice(&data[idx..idx + take]);
            self.bus.write_u32(fifo, u32::from_le_bytes(word));
            idx += 4;
        }

        self.wait_channel_halt(ch, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer_in_once(
        &mut self,
        ch: usize,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        ep_type: Dwc2EpType,
        mps: u16,
        pid: Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<PacketResult, Dwc2Fault> {
        self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
        self.bus.write_u32(reg::hc(ch, reg::HCSPLT), 0);

        let hctsiz = (out_buf.len() as u32 & bits::HCTSIZ_XFERSIZE_MASK)
            | (1u32 << bits::HCTSIZ_PKTCNT_SHIFT)
            | ((pid as u32) << bits::HCTSIZ_PID_SHIFT);
        self.bus.write_u32(reg::hc(ch, reg::HCTSIZ), hctsiz);

        let hcchar = self.encode_hcchar(dev_addr, speed, ep_num, true, ep_type, mps);
        self.bus.write_u32(reg::hc(ch, reg::HCCHAR), hcchar);

        self.wait_channel_halt(ch, Some(out_buf))
    }

    fn encode_hcchar(
        &self,
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        is_in: bool,
        ep_type: Dwc2EpType,
        mps: u16,
    ) -> u32 {
        let mut v = (u32::from(mps) & bits::HCCHAR_MPS_MASK)
            | ((u32::from(ep_num) & 0x0F) << bits::HCCHAR_EPNUM_SHIFT)
            | ((ep_type as u32) << bits::HCCHAR_EPTYPE_SHIFT)
            | bits::HCCHAR_MC_ONE
            | ((u32::from(dev_addr) & 0x7F) << bits::HCCHAR_DEVADDR_SHIFT)
            | bits::HCCHAR_CHENA;
        if is_in {
            v |= bits::HCCHAR_EPDIR_IN;
        }
        if speed == Dwc2Speed::Low {
            v |= bits::HCCHAR_LSPDDEV;
        }
        if ep_type == Dwc2EpType::Interrupt {
            let odd = (self.bus.read_u32(reg::HFNUM) & 1) == 0;
            if odd {
                v |= bits::HCCHAR_ODDFRM;
            }
        }
        v
    }

    fn wait_channel_halt(
        &mut self,
        ch: usize,
        mut rx_buf: Option<&mut [u8]>,
    ) -> Result<PacketResult, Dwc2Fault> {
        let mut rx_written = 0usize;

        for _ in 0..self.poll_budget {
            // Drain any RX FIFO packet waiting for this channel.
            if (self.bus.read_u32(reg::GINTSTS) & bits::GINTSTS_RXFLVL) != 0 {
                let status = self.bus.read_u32(reg::GRXSTSP);
                let pkt_ch = (status & bits::GRXSTSP_CHNUM_MASK) as usize;
                let bcnt =
                    ((status >> bits::GRXSTSP_BCNT_SHIFT) & bits::GRXSTSP_BCNT_MASK) as usize;
                let pktsts = (status >> bits::GRXSTSP_PKTSTS_SHIFT) & bits::GRXSTSP_PKTSTS_MASK;
                if pktsts == bits::PKTSTS_IN_DATA && bcnt > 0 {
                    let words = bcnt.div_ceil(4);
                    let fifo = reg::dfifo(pkt_ch);
                    for w_idx in 0..words {
                        let word = self.bus.read_u32(fifo).to_le_bytes();
                        if pkt_ch == ch {
                            if let Some(ref mut dst) = rx_buf {
                                let base = w_idx * 4;
                                for (b_off, &b) in word.iter().enumerate() {
                                    let pos = base + b_off;
                                    if pos < bcnt && rx_written < dst.len() {
                                        dst[rx_written] = b;
                                        rx_written += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let hcint = self.bus.read_u32(reg::hc(ch, reg::HCINT));
            if (hcint & bits::HCINT_CHHLTD) != 0 {
                self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
                if (hcint & bits::HCINT_STALL) != 0 {
                    return Err(Dwc2Fault::Stall);
                }
                let err_mask = bits::HCINT_XACTERR
                    | bits::HCINT_BBLERR
                    | bits::HCINT_FRMOVRUN
                    | bits::HCINT_DATATGLERR;
                if (hcint & err_mask) != 0 {
                    return Err(Dwc2Fault::TransactionError(hcint));
                }
                if (hcint & bits::HCINT_XFERCOMPL) != 0 {
                    return Ok(PacketResult::Completed(rx_written));
                }
                if (hcint & bits::HCINT_NAK) != 0 {
                    return Ok(PacketResult::Nak);
                }
                return Ok(PacketResult::Completed(rx_written));
            }
        }

        // Disable hung channel cleanly before returning timeout.
        let hcchar = self.bus.read_u32(reg::hc(ch, reg::HCCHAR));
        self.bus
            .write_u32(reg::hc(ch, reg::HCCHAR), hcchar | bits::HCCHAR_CHDIS);
        Err(Dwc2Fault::TransferTimeout)
    }
}
