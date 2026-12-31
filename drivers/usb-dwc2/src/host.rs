//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Synopsys DWC2 Host-Mode Internal-DMA
//! engine over [`RpiMmioBus`], [`Dwc2Clock`], and [`Dwc2DmaBuffer`].

use core::fmt;

use badger_rpi::RpiMmioBus;
use badger_usb_hid::UsbSetupPacket;

use crate::regs::{
    bits, reg, Dwc2Endpoint, Dwc2EpType, Dwc2Pid, Dwc2PortStatus, Dwc2Speed, Dwc2SplitRoute,
    DWC2_SNPSID_PREFIX, DWC2_SNPSID_PREFIX_MASK,
};

/// Monotonic microsecond delay contract for DWC2 reset & USB port-reset timing.
pub trait Dwc2Clock {
    /// Blocks for at least `us` microseconds.
    fn delay_us(&mut self, us: u32);
}

/// Hardware-blind, 4-byte-aligned DMA transfer buffer contract for DWC2 Internal DMA mode
/// (`GAHBCFG.DMAEN = 1`).
///
/// Thin hardware adapters (such as `adapter-rpi-zero`) implement this trait over a statically
/// aligned buffer with BCM2835 bus-alias translation (`phys | 0x4000_0000`) and ARMv6 `dsb`
/// barriers, keeping `badger-usb-dwc2` 100% `#![forbid(unsafe_code)]` and zero-heap.
pub trait Dwc2DmaBuffer {
    /// Usable DMA transfer buffer capacity in bytes (at least 64 bytes).
    fn capacity(&self) -> usize;
    /// 32-bit VideoCore/AHB bus address programmed into `HCDMA`.
    fn bus_addr(&self) -> u32;
    /// Copies `src` into the DMA buffer and synchronizes CPU writes before launching DMA OUT.
    fn write_from(&mut self, src: &[u8]);
    /// Synchronizes after DMA IN completion and copies `dst.len()` bytes out of the DMA buffer.
    fn read_into(&self, dst: &mut [u8]);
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

/// Maximum `CSPLIT` retries on `NYET` for Control (non-periodic) Split Transactions.
const CSPLIT_CONTROL_RETRIES: u32 = 64;
/// Maximum `CSPLIT` retries on `NYET` for Interrupt (periodic) Split Transactions.
const CSPLIT_INTERRUPT_RETRIES: u32 = 8;
/// Microframe wait between `NYET` retries on Complete-Split (`125 µs` = 1 High-Speed microframe).
const HS_MICROFRAME_US: u32 = 125;

/// Channel-transfer outcome for one USB packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PacketResult {
    /// Transfer completed (`bytes` received for IN, or `0` for OUT/SETUP).
    Completed(usize),
    /// Non-periodic Start-Split (`SSPLIT`) was acknowledged (`HCINT_ACK`) by the Hub TT.
    Ack,
    /// Channel halted cleanly (`HCINT_CHHLTD` alone with no error/NAK/NYET) — normal completion
    /// for USB 2.0 §11.14.2 Periodic Interrupt `SSPLIT`, which has no bus handshake.
    HaltedClean,
    /// Device responded with NAK (retry later on interrupt endpoints).
    Nak,
    /// High-Speed Hub TT responded with NYET (downstream LS/FS transaction still in flight).
    Nyet,
}

/// Immutable DWC2 host-channel binding pairing a channel index with its [`Dwc2Endpoint`].
#[derive(Clone, Copy)]
struct ChannelTarget {
    ch: usize,
    ep: Dwc2Endpoint,
    ep_type: Dwc2EpType,
}

impl ChannelTarget {
    const fn control(ep: Dwc2Endpoint) -> Self {
        Self {
            ch: 0,
            ep,
            ep_type: Dwc2EpType::Control,
        }
    }

    const fn interrupt(ep: Dwc2Endpoint) -> Self {
        Self {
            ch: 1,
            ep,
            ep_type: Dwc2EpType::Interrupt,
        }
    }
}

/// Hardware-blind Synopsys DWC2 USB Host controller operating in Internal DMA mode
/// (`GAHBCFG.DMAEN = 1`, `HCDMA` programmed per packet, atomic hardware `HCINT.CHHLTD`).
pub struct Dwc2Host<B, C, D> {
    bus: B,
    clock: C,
    dma: D,
    poll_budget: u32,
}

impl<B, C, D> Dwc2Host<B, C, D> {
    /// Code-free primary constructor binding `bus`, `clock`, `dma`, and per-transfer spin `poll_budget`.
    #[must_use]
    pub const fn new(bus: B, clock: C, dma: D, poll_budget: u32) -> Self {
        Self {
            bus,
            clock,
            dma,
            poll_budget,
        }
    }
}

impl<B: RpiMmioBus, C: Dwc2Clock, D: Dwc2DmaBuffer> Dwc2Host<B, C, D> {
    /// Resets the DWC2 core, forces Host Mode in Internal DMA mode, sizes the RX/TX FIFOs,
    /// and powers on the root port.
    pub fn init_host(&mut self) -> Result<u32, Dwc2Fault> {
        let snpsid = self.bus.read_u32(reg::GSNPSID);
        if (snpsid & DWC2_SNPSID_PREFIX_MASK) != DWC2_SNPSID_PREFIX {
            return Err(Dwc2Fault::UnexpectedCoreId(snpsid));
        }

        // Un-gate PHY and AHB clocks before touching core registers.
        self.bus.write_u32(reg::PCGCCTL, 0);

        // Select BCM2835 internal UTMI+ 8-bit PHY, disable SRP/HNP/ULPI VBUS overrides, and
        // force Host Mode before core soft-reset so the PHY clock domain latches cleanly.
        self.configure_utmi_host_mode();
        self.soft_reset()?;
        self.configure_utmi_host_mode();

        // Enable Internal DMA mode with polled host channels (global IRQ line masked).
        let ahb = (self.bus.read_u32(reg::GAHBCFG) & !(bits::GAHBCFG_GLBLINTRMSK | 0x1E))
            | bits::GAHBCFG_DMAEN;
        self.bus.write_u32(reg::GAHBCFG, ahb);

        // Configure 30/60 MHz UTMI+ PHY clock (required on BCM2835), FIFOs, and host channels.
        self.bus
            .write_u32(reg::HCFG, bits::HCFG_FSLSPCLKSEL_30_60MHZ);
        self.configure_fifos()?;
        self.clear_host_channels();

        // Clear pending core interrupts and enable root port power (wait 100 ms for device power-up).
        self.bus.write_u32(reg::GINTSTS, 0xFFFF_FFFF);
        let hprt = Dwc2PortStatus::from_raw(self.bus.read_u32(reg::HPRT));
        self.bus
            .write_u32(reg::HPRT, hprt.rmw_base() | bits::HPRT_PRTPWR);
        self.clock.delay_us(100_000);

        Ok(snpsid)
    }

    fn configure_utmi_host_mode(&mut self) {
        let mut usbcfg = self.bus.read_u32(reg::GUSBCFG);
        usbcfg &= !(bits::GUSBCFG_ULPI_UTMI_SEL
            | bits::GUSBCFG_PHYIF
            | bits::GUSBCFG_SRP_CAP
            | bits::GUSBCFG_HNP_CAP
            | bits::GUSBCFG_ULPI_EXT_VBUS_DRV
            | bits::GUSBCFG_TERM_SEL_DL_PULSE
            | bits::GUSBCFG_FORCE_DEV_MODE);
        usbcfg |= bits::GUSBCFG_FORCE_HOST_MODE;
        self.bus.write_u32(reg::GUSBCFG, usbcfg);
        self.clock.delay_us(25_000);
    }

    /// Blocks for at least `us` microseconds via the bound [`Dwc2Clock`].
    pub fn delay_us(&mut self, us: u32) {
        self.clock.delay_us(us);
    }

    /// Assigns USB address `new_addr` to a newly reset device at `ep` (address `0`) and waits the
    /// USB 2.0 §9.2.6.3 recovery interval (`10 ms`).
    pub fn set_address(&mut self, ep: Dwc2Endpoint, new_addr: u8) -> Result<(), Dwc2Fault> {
        self.control_no_data(
            ep,
            UsbSetupPacket::new(0x00, 0x05, u16::from(new_addr), 0, 0),
        )?;
        self.clock.delay_us(10_000);
        Ok(())
    }

    /// Activates USB configuration `config_value` on `ep` and allows `5 ms` settle time.
    pub fn set_configuration(
        &mut self,
        ep: Dwc2Endpoint,
        config_value: u8,
    ) -> Result<(), Dwc2Fault> {
        self.control_no_data(ep, UsbSetupPacket::set_configuration(config_value))?;
        self.clock.delay_us(5_000);
        Ok(())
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
        ep: Dwc2Endpoint,
        setup: UsbSetupPacket,
        out_buf: &mut [u8],
    ) -> Result<usize, Dwc2Fault> {
        let target = ChannelTarget::control(ep);
        let setup_bytes = setup.as_u64_le().to_le_bytes();
        self.transfer_out_retry(target, Dwc2Pid::Setup, &setup_bytes)?;

        let mut received = 0usize;
        let mut pid = Dwc2Pid::Data1;
        let max_pkt = usize::from(ep.mps().max(8));
        while received < out_buf.len() {
            let chunk_len = (out_buf.len() - received).min(max_pkt);
            let got =
                self.transfer_in_retry(target, pid, &mut out_buf[received..received + chunk_len])?;
            received += got;
            pid = pid.toggle();
            if got < chunk_len {
                break;
            }
        }

        // Status stage: zero-length OUT with DATA1.
        self.transfer_out_retry(target, Dwc2Pid::Data1, &[])?;
        Ok(received)
    }

    /// Executes a 2-stage USB Control-OUT transfer with no data phase (`SETUP` → `STATUS IN`).
    pub fn control_no_data(
        &mut self,
        ep: Dwc2Endpoint,
        setup: UsbSetupPacket,
    ) -> Result<(), Dwc2Fault> {
        let target = ChannelTarget::control(ep);
        let setup_bytes = setup.as_u64_le().to_le_bytes();
        self.transfer_out_retry(target, Dwc2Pid::Setup, &setup_bytes)?;
        let mut status_buf = [0u8; 0];
        let _ = self.transfer_in_retry(target, Dwc2Pid::Data1, &mut status_buf)?;
        Ok(())
    }

    /// Performs a single Interrupt-IN poll on channel `1` for an HID endpoint.
    /// Returns `Ok(Some(bytes))` when a new report arrived (and toggles `*pid`),
    /// `Ok(None)` when the device NAKed or hit a transient periodic frame overrun (`FRMOVRUN`),
    /// or `Err` on stall/hard transaction error (including `DATATGLERR` for caller-managed
    /// USB 2.0 §8.6.2 toggle resynchronization).
    pub fn interrupt_in(
        &mut self,
        ep: Dwc2Endpoint,
        pid: &mut Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<Option<usize>, Dwc2Fault> {
        let target = ChannelTarget::interrupt(ep);
        match self.transfer_in_once(target, *pid, out_buf) {
            Ok(PacketResult::Completed(n)) => {
                *pid = pid.toggle();
                Ok(Some(n))
            }
            Ok(
                PacketResult::Ack
                | PacketResult::HaltedClean
                | PacketResult::Nak
                | PacketResult::Nyet,
            ) => Ok(None),
            Err(Dwc2Fault::TransactionError(hcint)) if is_pure_frmovrun(hcint) => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn soft_reset(&mut self) -> Result<(), Dwc2Fault> {
        self.wait_grstctl_bit(bits::GRSTCTL_AHBIDLE, true)?;
        self.bus.write_u32(reg::GRSTCTL, bits::GRSTCTL_CSRST);
        self.wait_grstctl_bit(bits::GRSTCTL_CSRST, false)?;
        self.wait_grstctl_bit(bits::GRSTCTL_AHBIDLE, true)?;
        self.clock.delay_us(50_000);
        Ok(())
    }

    fn configure_fifos(&mut self) -> Result<(), Dwc2Fault> {
        // Partition BCM2835 internal FIFO RAM (4096 32-bit words):
        // RX = 1024 words, NP-TX = 512 words @ 1024, P-TX = 512 words @ 1536.
        self.bus.write_u32(reg::GRXFSIZ, 1024);
        self.bus.write_u32(reg::GNPTXFSIZ, (512 << 16) | 1024);
        self.bus.write_u32(reg::HPTXFSIZ, (512 << 16) | 1536);

        self.bus.write_u32(
            reg::GRSTCTL,
            bits::GRSTCTL_TXFFLSH | bits::GRSTCTL_TXFNUM_ALL,
        );
        self.wait_grstctl_bit(bits::GRSTCTL_TXFFLSH, false)?;
        self.bus.write_u32(reg::GRSTCTL, bits::GRSTCTL_RXFFLSH);
        self.wait_grstctl_bit(bits::GRSTCTL_RXFFLSH, false)
    }

    fn clear_host_channels(&mut self) {
        for ch in 0..reg::HOST_CHANNEL_COUNT {
            self.bus.write_u32(reg::hc(ch, reg::HCINTMSK), 0);
            self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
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

    fn transfer_out_retry(
        &mut self,
        target: ChannelTarget,
        pid: Dwc2Pid,
        data: &[u8],
    ) -> Result<(), Dwc2Fault> {
        for _ in 0..64 {
            match self.transfer_out_once(target, pid, data)? {
                PacketResult::Completed(_) => return Ok(()),
                PacketResult::Ack
                | PacketResult::HaltedClean
                | PacketResult::Nak
                | PacketResult::Nyet => {
                    self.clock.delay_us(1_000);
                }
            }
        }
        Err(Dwc2Fault::TransferTimeout)
    }

    fn transfer_in_retry(
        &mut self,
        target: ChannelTarget,
        pid: Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<usize, Dwc2Fault> {
        for _ in 0..64 {
            match self.transfer_in_once(target, pid, out_buf)? {
                PacketResult::Completed(n) => return Ok(n),
                PacketResult::Ack
                | PacketResult::HaltedClean
                | PacketResult::Nak
                | PacketResult::Nyet => {
                    self.clock.delay_us(1_000);
                }
            }
        }
        Err(Dwc2Fault::TransferTimeout)
    }

    fn transfer_out_once(
        &mut self,
        target: ChannelTarget,
        pid: Dwc2Pid,
        data: &[u8],
    ) -> Result<PacketResult, Dwc2Fault> {
        let send_len = data.len().min(self.dma.capacity());
        if send_len > 0 {
            self.dma.write_from(&data[..send_len]);
        }
        if let Some(split) = target.ep.split() {
            return self.transfer_out_split(target, split, pid, send_len);
        }
        self.launch_channel_out(target, 0, pid, send_len as u32)
    }

    fn transfer_out_split(
        &mut self,
        target: ChannelTarget,
        split: Dwc2SplitRoute,
        pid: Dwc2Pid,
        send_len: usize,
    ) -> Result<PacketResult, Dwc2Fault> {
        // Phase 1: Start-Split (SSPLIT) sends the OUT/SETUP token + payload to the Hub TT.
        match self.launch_channel_out(target, split.encode_hcsplt(false), pid, send_len as u32)? {
            PacketResult::Ack | PacketResult::Completed(_) | PacketResult::HaltedClean => {}
            PacketResult::Nak | PacketResult::Nyet => return Ok(PacketResult::Nak),
        }

        // Phase 2: Complete-Split (CSPLIT) polls the Hub TT for downstream handshake (`XferSize = 0`).
        let csplit_reg = split.encode_hcsplt(true);
        for _ in 0..CSPLIT_CONTROL_RETRIES {
            match self.launch_channel_out(target, csplit_reg, pid, 0)? {
                PacketResult::Completed(_) | PacketResult::Ack => {
                    return Ok(PacketResult::Completed(0));
                }
                PacketResult::Nyet => self.clock.delay_us(HS_MICROFRAME_US),
                PacketResult::Nak | PacketResult::HaltedClean => return Ok(PacketResult::Nak),
            }
        }
        Ok(PacketResult::Nak)
    }

    fn launch_channel_out(
        &mut self,
        target: ChannelTarget,
        hcsplt: u32,
        pid: Dwc2Pid,
        xfer_size: u32,
    ) -> Result<PacketResult, Dwc2Fault> {
        self.bus
            .write_u32(reg::hc(target.ch, reg::HCINT), bits::HCINT_ALL);
        self.bus.write_u32(reg::hc(target.ch, reg::HCSPLT), hcsplt);

        let hctsiz = (xfer_size & bits::HCTSIZ_XFERSIZE_MASK)
            | (1u32 << bits::HCTSIZ_PKTCNT_SHIFT)
            | ((pid as u32) << bits::HCTSIZ_PID_SHIFT);
        self.bus.write_u32(reg::hc(target.ch, reg::HCTSIZ), hctsiz);
        self.bus
            .write_u32(reg::hc(target.ch, reg::HCDMA), self.dma.bus_addr());

        let hcchar = self.encode_hcchar(target, false);
        self.bus.write_u32(reg::hc(target.ch, reg::HCCHAR), hcchar);

        self.wait_dma_halt(target.ch, target.ep_type == Dwc2EpType::Interrupt, 0, None)
    }

    fn transfer_in_once(
        &mut self,
        target: ChannelTarget,
        pid: Dwc2Pid,
        out_buf: &mut [u8],
    ) -> Result<PacketResult, Dwc2Fault> {
        // Synopsys DWC2 requires IN HCTSIZ.XferSize to be an integer multiple of MPS (or 0 for ZLP).
        let xfer_size = if out_buf.is_empty() {
            0u32
        } else {
            u32::from(target.ep.mps().max(8)).min(self.dma.capacity() as u32)
        };
        if let Some(split) = target.ep.split() {
            return self.transfer_in_split(target, split, pid, xfer_size, out_buf);
        }
        self.launch_channel_in(target, 0, pid, xfer_size, Some(out_buf))
    }

    fn transfer_in_split(
        &mut self,
        target: ChannelTarget,
        split: Dwc2SplitRoute,
        pid: Dwc2Pid,
        xfer_size: u32,
        out_buf: &mut [u8],
    ) -> Result<PacketResult, Dwc2Fault> {
        let is_periodic = target.ep_type == Dwc2EpType::Interrupt;
        if is_periodic {
            self.wait_safe_periodic_microframe();
        }

        // Phase 1: Start-Split (SSPLIT) schedules the downstream IN transaction on the Hub TT.
        // USB 2.0 §11.14.2: Control SSPLIT receives ACK; Periodic Interrupt SSPLIT has NO bus
        // handshake so BCM2835 DWC2 halts cleanly with `HCINT_CHHLTD` alone (`HaltedClean`).
        match self.launch_channel_in(target, split.encode_hcsplt(false), pid, xfer_size, None) {
            Ok(PacketResult::Ack | PacketResult::Completed(_) | PacketResult::HaltedClean) => {}
            Ok(PacketResult::Nak | PacketResult::Nyet) => return Ok(PacketResult::Nak),
            Err(Dwc2Fault::TransactionError(hcint)) if is_periodic && is_pure_frmovrun(hcint) => {
                return Ok(PacketResult::Nak);
            }
            Err(err) => return Err(err),
        }

        // USB 2.0 §11.18.4: schedule the first Periodic Interrupt CSPLIT two microframes after
        // SSPLIT (`u + 2`): wait 1 microframe here, then `ODDFRM` targets the following microframe.
        if is_periodic {
            self.clock.delay_us(HS_MICROFRAME_US);
        }

        // Phase 2: Complete-Split (CSPLIT) fetches the downstream IN payload from the Hub TT.
        let csplit_reg = split.encode_hcsplt(true);
        let max_retries = if is_periodic {
            CSPLIT_INTERRUPT_RETRIES
        } else {
            CSPLIT_CONTROL_RETRIES
        };
        for _ in 0..max_retries {
            match self.launch_channel_in(target, csplit_reg, pid, xfer_size, Some(out_buf)) {
                Ok(PacketResult::Completed(n)) => return Ok(PacketResult::Completed(n)),
                Ok(PacketResult::Nyet) => self.clock.delay_us(HS_MICROFRAME_US),
                Ok(PacketResult::Nak | PacketResult::Ack | PacketResult::HaltedClean) => {
                    return Ok(PacketResult::Nak);
                }
                Err(Dwc2Fault::TransactionError(hcint))
                    if is_periodic && is_pure_frmovrun(hcint) =>
                {
                    return Ok(PacketResult::Nak);
                }
                Err(err) => return Err(err),
            }
        }
        Ok(PacketResult::Nak)
    }

    fn launch_channel_in(
        &mut self,
        target: ChannelTarget,
        hcsplt: u32,
        pid: Dwc2Pid,
        xfer_size: u32,
        rx_buf: Option<&mut [u8]>,
    ) -> Result<PacketResult, Dwc2Fault> {
        self.bus
            .write_u32(reg::hc(target.ch, reg::HCINT), bits::HCINT_ALL);
        self.bus.write_u32(reg::hc(target.ch, reg::HCSPLT), hcsplt);

        let hctsiz = (xfer_size & bits::HCTSIZ_XFERSIZE_MASK)
            | (1u32 << bits::HCTSIZ_PKTCNT_SHIFT)
            | ((pid as u32) << bits::HCTSIZ_PID_SHIFT);
        self.bus.write_u32(reg::hc(target.ch, reg::HCTSIZ), hctsiz);
        self.bus
            .write_u32(reg::hc(target.ch, reg::HCDMA), self.dma.bus_addr());

        let hcchar = self.encode_hcchar(target, true);
        self.bus.write_u32(reg::hc(target.ch, reg::HCCHAR), hcchar);

        self.wait_dma_halt(
            target.ch,
            target.ep_type == Dwc2EpType::Interrupt,
            xfer_size,
            rx_buf,
        )
    }

    /// USB 2.0 §11.18.4: ensure a periodic `SSPLIT` starts in microframe `0..=4` (`HFNUM & 7 <= 3`,
    /// scheduled via `ODDFRM` in the next microframe) so `CSPLIT` at `u + 2` and `NYET` retries
    /// stay within the same 1 ms full-speed frame.
    fn wait_safe_periodic_microframe(&mut self) {
        let initial = self.bus.read_u32(reg::HFNUM);
        if (initial & 0x7) <= 3 {
            return;
        }
        for _ in 0..6 {
            self.clock.delay_us(HS_MICROFRAME_US);
            let cur = self.bus.read_u32(reg::HFNUM);
            if cur == initial || (cur & 0x7) <= 3 {
                break;
            }
        }
    }

    fn encode_hcchar(&self, target: ChannelTarget, is_in: bool) -> u32 {
        let mut v = (u32::from(target.ep.mps()) & bits::HCCHAR_MPS_MASK)
            | ((u32::from(target.ep.ep_num()) & 0x0F) << bits::HCCHAR_EPNUM_SHIFT)
            | ((target.ep_type as u32) << bits::HCCHAR_EPTYPE_SHIFT)
            | bits::HCCHAR_MC_ONE
            | ((u32::from(target.ep.dev_addr()) & 0x7F) << bits::HCCHAR_DEVADDR_SHIFT)
            | bits::HCCHAR_CHENA;
        if is_in {
            v |= bits::HCCHAR_EPDIR_IN;
        }
        if target.ep.speed() == Dwc2Speed::Low {
            v |= bits::HCCHAR_LSPDDEV;
        }
        if target.ep_type == Dwc2EpType::Interrupt {
            let odd = (self.bus.read_u32(reg::HFNUM) & 1) == 0;
            if odd {
                v |= bits::HCCHAR_ODDFRM;
            }
        }
        v
    }

    /// Explicitly halts channel `ch` if `HCCHAR.CHENA` is still set (used on timeout or when a
    /// periodic NAK/NYET arrives before auto-halt).
    fn halt_channel(&mut self, ch: usize, is_periodic: bool) {
        let hcint = self.bus.read_u32(reg::hc(ch, reg::HCINT));
        if (hcint & bits::HCINT_CHHLTD) == 0 {
            let mut hcchar = self.bus.read_u32(reg::hc(ch, reg::HCCHAR));
            if (hcchar & bits::HCCHAR_CHENA) != 0 {
                if is_periodic {
                    let odd = (self.bus.read_u32(reg::HFNUM) & 1) == 0;
                    if odd {
                        hcchar |= bits::HCCHAR_ODDFRM;
                    } else {
                        hcchar &= !bits::HCCHAR_ODDFRM;
                    }
                }
                self.bus.write_u32(
                    reg::hc(ch, reg::HCCHAR),
                    hcchar | bits::HCCHAR_CHENA | bits::HCCHAR_CHDIS,
                );
                for _ in 0..self.poll_budget {
                    if (self.bus.read_u32(reg::hc(ch, reg::HCINT)) & bits::HCINT_CHHLTD) != 0 {
                        break;
                    }
                    self.clock.delay_us(1);
                }
            }
        }
        self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
    }

    /// Polls `HCINT` in DWC2 Internal DMA mode until `CHHLTD` asserts atomically (or periodic
    /// `NAK`/`NYET` requires an explicit halt), then reads back received DMA bytes via [`Dwc2DmaBuffer`].
    fn wait_dma_halt(
        &mut self,
        ch: usize,
        is_periodic: bool,
        in_xfer_size: u32,
        rx_buf: Option<&mut [u8]>,
    ) -> Result<PacketResult, Dwc2Fault> {
        let err_mask = bits::HCINT_XACTERR
            | bits::HCINT_BBLERR
            | bits::HCINT_FRMOVRUN
            | bits::HCINT_DATATGLERR;

        for _ in 0..self.poll_budget {
            let hcint = self.bus.read_u32(reg::hc(ch, reg::HCINT));
            let halted = (hcint & bits::HCINT_CHHLTD) != 0;
            let periodic_wait = is_periodic && (hcint & (bits::HCINT_NAK | bits::HCINT_NYET)) != 0;
            if halted || periodic_wait {
                if !halted {
                    self.halt_channel(ch, is_periodic);
                } else {
                    self.bus.write_u32(reg::hc(ch, reg::HCINT), bits::HCINT_ALL);
                }

                if (hcint & bits::HCINT_STALL) != 0 {
                    return Err(Dwc2Fault::Stall);
                }
                if (hcint & err_mask) != 0 {
                    return Err(Dwc2Fault::TransactionError(hcint));
                }
                if (hcint & bits::HCINT_XFERCOMPL) != 0 {
                    if let Some(dst) = rx_buf {
                        let rem = self.bus.read_u32(reg::hc(ch, reg::HCTSIZ))
                            & bits::HCTSIZ_XFERSIZE_MASK;
                        let actual = (in_xfer_size.saturating_sub(rem)) as usize;
                        let got = actual.min(dst.len());
                        if got > 0 {
                            self.dma.read_into(&mut dst[..got]);
                        }
                        return Ok(PacketResult::Completed(got));
                    }
                    return Ok(PacketResult::Completed(0));
                }
                if (hcint & bits::HCINT_NYET) != 0 {
                    return Ok(PacketResult::Nyet);
                }
                if (hcint & bits::HCINT_NAK) != 0 {
                    return Ok(PacketResult::Nak);
                }
                if (hcint & bits::HCINT_ACK) != 0 {
                    return Ok(PacketResult::Ack);
                }
                return Ok(PacketResult::HaltedClean);
            }

            self.clock.delay_us(1);
        }

        self.halt_channel(ch, is_periodic);
        Err(Dwc2Fault::TransferTimeout)
    }
}

/// Returns `true` when `hcint` reports only a transient periodic frame overrun (`FRMOVRUN`)
/// without hard CRC, babble, or data-toggle errors.
const fn is_pure_frmovrun(hcint: u32) -> bool {
    (hcint & bits::HCINT_FRMOVRUN) != 0
        && (hcint & (bits::HCINT_XACTERR | bits::HCINT_BBLERR | bits::HCINT_DATATGLERR)) == 0
}
