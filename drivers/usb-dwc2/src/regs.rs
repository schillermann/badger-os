//! Architectural Synopsys DesignWare Core 2 (DWC2) USB-2.0 OTG register map and immutable
//! value objects for Raspberry Pi Zero (`BCM2835`, MMIO base `0x2098_0000`).

/// Physical MMIO base of the DWC2 USB-OTG controller on Raspberry Pi Zero (`BCM2835`).
pub const BCM2835_USB_BASE: u64 = 0x2098_0000;
/// MMIO aperture size needed for DWC2 core + host channels + Channel 0/1 PIO Data FIFOs.
pub const DWC2_MMIO_SPAN: usize = 0x3000;

/// Expected Synopsys DWC2 core vendor/product ID prefix (`"OT"` = `0x4F54_xxxx`).
pub const DWC2_SNPSID_PREFIX_MASK: u32 = 0xFFFF_0000;
pub const DWC2_SNPSID_PREFIX: u32 = 0x4F54_0000;

/// DWC2 core & host register byte offsets.
pub mod reg {
    // --- Core Global Registers ---
    pub const GAHBCFG: usize = 0x008;
    pub const GUSBCFG: usize = 0x00C;
    pub const GRSTCTL: usize = 0x010;
    pub const GINTSTS: usize = 0x014;
    pub const GINTMSK: usize = 0x018;
    pub const GRXSTSP: usize = 0x020;
    pub const GRXFSIZ: usize = 0x024;
    pub const GNPTXFSIZ: usize = 0x028;
    pub const GSNPSID: usize = 0x040;
    pub const HPTXFSIZ: usize = 0x100;

    // --- Host Mode Registers ---
    pub const HCFG: usize = 0x400;
    pub const HFNUM: usize = 0x408;
    pub const HPRT: usize = 0x440;

    // --- Host Channel Registers (stride 0x20 per channel) ---
    pub const HC_BASE: usize = 0x500;
    pub const HC_STRIDE: usize = 0x20;
    pub const HOST_CHANNEL_COUNT: usize = 8;
    pub const HCCHAR: usize = 0x00;
    pub const HCSPLT: usize = 0x04;
    pub const HCINT: usize = 0x08;
    pub const HCINTMSK: usize = 0x0C;
    pub const HCTSIZ: usize = 0x10;
    pub const HCDMA: usize = 0x14;

    // --- Power & Clock Gating ---
    pub const PCGCCTL: usize = 0xE00;

    // --- PIO Data FIFOs (stride 0x1000 per channel) ---
    pub const DFIFO_BASE: usize = 0x1000;
    pub const DFIFO_STRIDE: usize = 0x1000;

    /// Byte offset of host channel `ch` register `field`.
    #[must_use]
    pub const fn hc(ch: usize, field: usize) -> usize {
        HC_BASE + ch * HC_STRIDE + field
    }

    /// Byte offset of PIO data FIFO for channel `ch`.
    #[must_use]
    pub const fn dfifo(ch: usize) -> usize {
        DFIFO_BASE + ch * DFIFO_STRIDE
    }
}

/// DWC2 bitfield constants.
pub mod bits {
    // GAHBCFG
    pub const GAHBCFG_GLBLINTRMSK: u32 = 1 << 0;
    pub const GAHBCFG_DMAEN: u32 = 1 << 5;

    // GUSBCFG
    pub const GUSBCFG_PHYIF: u32 = 1 << 3;
    pub const GUSBCFG_ULPI_UTMI_SEL: u32 = 1 << 4;
    pub const GUSBCFG_SRP_CAP: u32 = 1 << 8;
    pub const GUSBCFG_HNP_CAP: u32 = 1 << 9;
    pub const GUSBCFG_ULPI_EXT_VBUS_DRV: u32 = 1 << 20;
    pub const GUSBCFG_TERM_SEL_DL_PULSE: u32 = 1 << 22;
    pub const GUSBCFG_FORCE_HOST_MODE: u32 = 1 << 29;
    pub const GUSBCFG_FORCE_DEV_MODE: u32 = 1 << 30;

    // GRSTCTL
    pub const GRSTCTL_CSRST: u32 = 1 << 0;
    pub const GRSTCTL_RXFFLSH: u32 = 1 << 4;
    pub const GRSTCTL_TXFFLSH: u32 = 1 << 5;
    pub const GRSTCTL_TXFNUM_ALL: u32 = 0x10 << 6;
    pub const GRSTCTL_AHBIDLE: u32 = 1 << 31;

    // GINTSTS
    pub const GINTSTS_RXFLVL: u32 = 1 << 4;

    // GRXSTSP
    pub const GRXSTSP_CHNUM_MASK: u32 = 0x0F;
    pub const GRXSTSP_BCNT_SHIFT: u32 = 4;
    pub const GRXSTSP_BCNT_MASK: u32 = 0x7FF;
    pub const GRXSTSP_PKTSTS_SHIFT: u32 = 17;
    pub const GRXSTSP_PKTSTS_MASK: u32 = 0x0F;
    /// Packet status: IN data packet received (`0b0010`).
    pub const PKTSTS_IN_DATA: u32 = 2;

    // HCFG
    /// UTMI+ High-Speed PHY clock selection (`30/60 MHz`, `2'b00`) required on BCM2835.
    pub const HCFG_FSLSPCLKSEL_30_60MHZ: u32 = 0;

    // HPRT
    pub const HPRT_PRTCONNSTS: u32 = 1 << 0;
    pub const HPRT_PRTCONNDET: u32 = 1 << 1;
    pub const HPRT_PRTENA: u32 = 1 << 2;
    pub const HPRT_PRTENCHNG: u32 = 1 << 3;
    pub const HPRT_PRTOVRCURRCHNG: u32 = 1 << 5;
    pub const HPRT_PRTRST: u32 = 1 << 8;
    pub const HPRT_PRTPWR: u32 = 1 << 12;
    pub const HPRT_PRTSPD_SHIFT: u32 = 17;
    pub const HPRT_PRTSPD_MASK: u32 = 0x3;
    /// Bits in `HPRT` that MUST be masked to `0` during read-modify-write so we never
    /// accidentally disable the port (`PRTENA`) or clear unrelated W1C change bits.
    pub const HPRT_W1C_MASK: u32 =
        HPRT_PRTCONNDET | HPRT_PRTENA | HPRT_PRTENCHNG | HPRT_PRTOVRCURRCHNG;

    // HCCHAR
    pub const HCCHAR_MPS_MASK: u32 = 0x7FF;
    pub const HCCHAR_EPNUM_SHIFT: u32 = 11;
    pub const HCCHAR_EPDIR_IN: u32 = 1 << 15;
    pub const HCCHAR_LSPDDEV: u32 = 1 << 17;
    pub const HCCHAR_EPTYPE_SHIFT: u32 = 18;
    pub const HCCHAR_MC_ONE: u32 = 1 << 20;
    pub const HCCHAR_DEVADDR_SHIFT: u32 = 22;
    pub const HCCHAR_ODDFRM: u32 = 1 << 29;
    pub const HCCHAR_CHDIS: u32 = 1 << 30;
    pub const HCCHAR_CHENA: u32 = 1 << 31;

    // HCSPLT (USB 2.0 High-Speed Hub Transaction Translator Split Control)
    pub const HCSPLT_PRTADDR_MASK: u32 = 0x7F;
    pub const HCSPLT_HUBADDR_SHIFT: u32 = 7;
    pub const HCSPLT_HUBADDR_MASK: u32 = 0x7F;
    pub const HCSPLT_XACTPOS_ALL: u32 = 0b11 << 14;
    pub const HCSPLT_COMPSPLT: u32 = 1 << 16;
    pub const HCSPLT_SPLTENA: u32 = 1 << 31;

    // HCINT
    pub const HCINT_XFERCOMPL: u32 = 1 << 0;
    pub const HCINT_CHHLTD: u32 = 1 << 1;
    pub const HCINT_STALL: u32 = 1 << 3;
    pub const HCINT_NAK: u32 = 1 << 4;
    pub const HCINT_ACK: u32 = 1 << 5;
    pub const HCINT_NYET: u32 = 1 << 6;
    pub const HCINT_XACTERR: u32 = 1 << 7;
    pub const HCINT_BBLERR: u32 = 1 << 8;
    pub const HCINT_FRMOVRUN: u32 = 1 << 9;
    pub const HCINT_DATATGLERR: u32 = 1 << 10;
    pub const HCINT_ALL: u32 = 0x07FF;

    // HCTSIZ
    pub const HCTSIZ_XFERSIZE_MASK: u32 = 0x7_FFFF;
    pub const HCTSIZ_PKTCNT_SHIFT: u32 = 19;
    pub const HCTSIZ_PID_SHIFT: u32 = 29;
}

/// Negotiated USB root-port speed reported in `HPRT.PRTSPD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dwc2Speed {
    /// USB 2.0 High-Speed (480 Mbps, code `0`).
    High,
    /// USB 1.1 Full-Speed (12 Mbps, code `1`).
    Full,
    /// USB 1.1 Low-Speed (1.5 Mbps, code `2`).
    Low,
}

impl Dwc2Speed {
    /// Decodes `HPRT.PRTSPD` 2-bit field.
    #[must_use]
    pub const fn from_hprt_bits(raw: u32) -> Self {
        match raw & bits::HPRT_PRTSPD_MASK {
            0 => Self::High,
            2 => Self::Low,
            _ => Self::Full,
        }
    }

    /// Default Endpoint-0 max packet size before `GET_DESCRIPTOR(Device)` completes.
    #[must_use]
    pub const fn default_ep0_mps(self) -> u16 {
        match self {
            Self::Low => 8,
            Self::Full => 8,
            Self::High => 64,
        }
    }
}

/// USB data PID encoding for `HCTSIZ.PID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Dwc2Pid {
    /// `DATA0` (`0b00`).
    Data0 = 0,
    /// `DATA1` (`0b10`).
    Data1 = 2,
    /// `SETUP` (`0b11`).
    Setup = 3,
}

impl Dwc2Pid {
    /// Toggles `DATA0 ↔ DATA1` for successive USB packets.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Data0 => Self::Data1,
            Self::Data1 | Self::Setup => Self::Data0,
        }
    }
}

/// USB endpoint transfer type encoding for `HCCHAR.EPTYPE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Dwc2EpType {
    /// Control endpoint (`0b00`).
    Control = 0,
    /// Interrupt endpoint (`0b11`).
    Interrupt = 3,
}

/// Immutable decoded snapshot of the DWC2 root-port `HPRT` register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dwc2PortStatus(u32);

impl Dwc2PortStatus {
    /// Code-free primary constructor from raw `HPRT` word.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw register value.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Whether a USB device is physically attached to the OTG root port.
    #[must_use]
    pub const fn is_connected(self) -> bool {
        (self.0 & bits::HPRT_PRTCONNSTS) != 0
    }

    /// Whether the root port is enabled after reset.
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        (self.0 & bits::HPRT_PRTENA) != 0
    }

    /// Negotiated USB speed of the attached root-port device.
    #[must_use]
    pub const fn speed(self) -> Dwc2Speed {
        Dwc2Speed::from_hprt_bits(self.0 >> bits::HPRT_PRTSPD_SHIFT)
    }

    /// Safe base word for read-modify-write updates (masks out W1C and `PRTENA` bits).
    #[must_use]
    pub const fn rmw_base(self) -> u32 {
        self.0 & !bits::HPRT_W1C_MASK
    }
}

/// Immutable USB 2.0 Transaction Translator (TT) route for DWC2 Split Transactions (`HCSPLT`)
/// targeting a Low-Speed or Full-Speed device behind a High-Speed USB 2.0 hub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dwc2SplitRoute {
    hub_addr: u8,
    port_num: u8,
}

impl Dwc2SplitRoute {
    /// Code-free primary constructor binding parent High-Speed hub USB address (`1..=127`) and
    /// 1-based downstream port number (`1..=127`).
    #[must_use]
    pub const fn new(hub_addr: u8, port_num: u8) -> Self {
        Self { hub_addr, port_num }
    }

    /// USB device address of the parent High-Speed Transaction Translator hub.
    #[must_use]
    pub const fn hub_addr(self) -> u8 {
        self.hub_addr
    }

    /// 1-based downstream port number on the parent hub.
    #[must_use]
    pub const fn port_num(self) -> u8 {
        self.port_num
    }

    /// Encodes `HCSPLT` for either Start-Split (`complete = false`) or Complete-Split (`true`).
    #[must_use]
    pub const fn encode_hcsplt(self, complete: bool) -> u32 {
        let mut v = bits::HCSPLT_SPLTENA
            | ((self.hub_addr as u32 & bits::HCSPLT_HUBADDR_MASK) << bits::HCSPLT_HUBADDR_SHIFT)
            | (self.port_num as u32 & bits::HCSPLT_PRTADDR_MASK)
            | bits::HCSPLT_XACTPOS_ALL;
        if complete {
            v |= bits::HCSPLT_COMPSPLT;
        }
        v
    }
}

/// Immutable USB endpoint address identity for [`crate::Dwc2Host`] transfers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dwc2Endpoint {
    dev_addr: u8,
    speed: Dwc2Speed,
    ep_num: u8,
    mps: u16,
    split: Option<Dwc2SplitRoute>,
}

impl Dwc2Endpoint {
    /// Code-free primary constructor for a Control EP0 endpoint.
    #[must_use]
    pub const fn control(
        dev_addr: u8,
        speed: Dwc2Speed,
        mps: u16,
        split: Option<Dwc2SplitRoute>,
    ) -> Self {
        Self {
            dev_addr,
            speed,
            ep_num: 0,
            mps,
            split,
        }
    }

    /// Code-free primary constructor for an Interrupt endpoint (`ep_num` in `1..=15`).
    #[must_use]
    pub const fn interrupt(
        dev_addr: u8,
        speed: Dwc2Speed,
        ep_num: u8,
        mps: u16,
        split: Option<Dwc2SplitRoute>,
    ) -> Self {
        Self {
            dev_addr,
            speed,
            ep_num,
            mps,
            split,
        }
    }

    /// USB device address (`0..=127`).
    #[must_use]
    pub const fn dev_addr(self) -> u8 {
        self.dev_addr
    }

    /// Negotiated USB speed (`Low`, `Full`, or `High`).
    #[must_use]
    pub const fn speed(self) -> Dwc2Speed {
        self.speed
    }

    /// Endpoint number (`0..=15`).
    #[must_use]
    pub const fn ep_num(self) -> u8 {
        self.ep_num
    }

    /// Maximum packet size in bytes.
    #[must_use]
    pub const fn mps(self) -> u16 {
        self.mps
    }

    /// Optional High-Speed Hub Transaction Translator split route.
    #[must_use]
    pub const fn split(self) -> Option<Dwc2SplitRoute> {
        self.split
    }
}
