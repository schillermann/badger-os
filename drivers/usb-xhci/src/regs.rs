//! Architectural xHCI 1.0/1.1 register offsets, bitmasks, and immutable capability/port
//! value objects (`#![no_std]`, `#![forbid(unsafe_code)]`).

#![forbid(unsafe_code)]

use badger_x86_64::{BusFault, MmioBus};

/// Minimum MMIO register window mapped from PCI `BAR0` (`64 KiB` covers Capability, Operational,
/// Runtime, Doorbell, and Extended Capability blocks on standard Intel/QEMU xHCI controllers).
pub const XHCI_MMIO_SPAN: usize = 0x1_0000;

// --- Capability register offsets (relative to BAR0) ---
/// Capability Register Length (`[7:0]`) & Interface Version (`[31:16]`).
pub const CAP_CAPLENGTH_VERSION: usize = 0x00;
/// Structural Parameters 1 (`MaxSlots [7:0]`, `MaxIntrs [18:8]`, `MaxPorts [31:24]`).
pub const CAP_HCSPARAMS1: usize = 0x04;
/// Structural Parameters 2 (`MaxScratchpadBufs Hi [25:21]`, `Lo [31:27]`).
pub const CAP_HCSPARAMS2: usize = 0x08;
/// Capability Parameters 1 (`AC64 [0]`, `CSZ [2]`, `xECP [31:16]`).
pub const CAP_HCCPARAMS1: usize = 0x10;
/// Doorbell Array Offset (`[31:2]`, 4-byte aligned).
pub const CAP_DBOFF: usize = 0x14;
/// Runtime Register Space Offset (`[31:5]`, 32-byte aligned).
pub const CAP_RTSOFF: usize = 0x18;

// --- Operational register offsets (relative to `op_base`) ---
/// USB Command register.
pub const OP_USBCMD: usize = 0x00;
/// USB Status register.
pub const OP_USBSTS: usize = 0x04;
/// Command Ring Control Register (64-bit: low `+0x18`, high `+0x1C`).
pub const OP_CRCR_LO: usize = 0x18;
pub const OP_CRCR_HI: usize = 0x1C;
/// Device Context Base Address Array Pointer (64-bit: low `+0x30`, high `+0x34`).
pub const OP_DCBAAP_LO: usize = 0x30;
pub const OP_DCBAAP_HI: usize = 0x34;
/// Configure register (`MaxSlotsEn [7:0]`).
pub const OP_CONFIG: usize = 0x38;
/// First Port Status & Control register (`PORTSC` for 1-based port 1).
pub const OP_PORTSC_BASE: usize = 0x400;
/// Byte stride between consecutive root-hub port register sets.
pub const OP_PORT_STRIDE: usize = 0x10;

// --- `USBCMD` bits ---
/// Run/Stop (`1` = Run, `0` = Stop).
pub const USBCMD_RS: u32 = 1 << 0;
/// Host Controller Reset.
pub const USBCMD_HCRST: u32 = 1 << 1;

// --- `USBSTS` bits ---
/// Host Controller Halted.
pub const USBSTS_HCH: u32 = 1 << 0;
/// Host System Error.
pub const USBSTS_HSE: u32 = 1 << 2;
/// Event Interrupt (RW1C).
pub const USBSTS_EINT: u32 = 1 << 3;
/// Controller Not Ready (`0` = ready after reset).
pub const USBSTS_CNR: u32 = 1 << 11;

// --- `CRCR` bits ---
/// Ring Cycle State (`RCS`).
pub const CRCR_RCS: u64 = 1 << 0;

// --- Runtime Interrupter 0 register offsets (relative to `rt_base`) ---
/// Interrupter 0 Management (`IMAN`).
pub const RT_IR0_IMAN: usize = 0x20;
/// Interrupter 0 Event Ring Segment Table Size (`ERSTSZ`).
pub const RT_IR0_ERSTSZ: usize = 0x28;
/// Interrupter 0 Event Ring Segment Table Base Address (`ERSTBA`, 64-bit).
pub const RT_IR0_ERSTBA_LO: usize = 0x30;
pub const RT_IR0_ERSTBA_HI: usize = 0x34;
/// Interrupter 0 Event Ring Dequeue Pointer (`ERDP`, 64-bit).
pub const RT_IR0_ERDP_LO: usize = 0x38;
pub const RT_IR0_ERDP_HI: usize = 0x3C;

/// `ERDP` bit 3: Event Handler Busy (`EHB`, RW1C — write `1` to clear).
pub const ERDP_EHB: u64 = 1 << 3;

// --- `PORTSC` bits ---
/// Current Connect Status (`CCS`).
pub const PORTSC_CCS: u32 = 1 << 0;
/// Port Enabled/Disabled (`PED`, RW1CS — never write `1` accidentally).
pub const PORTSC_PED: u32 = 1 << 1;
/// Port Reset (`PR`).
pub const PORTSC_PR: u32 = 1 << 4;
/// Port Power (`PP` — preserve when writing `PORTSC`).
pub const PORTSC_PP: u32 = 1 << 9;
/// Connect Status Change (RW1C).
pub const PORTSC_CSC: u32 = 1 << 17;
/// Port Enabled/Disabled Change (RW1C).
pub const PORTSC_PEC: u32 = 1 << 18;
/// Warm Port Reset Change (RW1C).
pub const PORTSC_WRC: u32 = 1 << 19;
/// Over-current Change (RW1C).
pub const PORTSC_OCC: u32 = 1 << 20;
/// Port Reset Change (RW1C).
pub const PORTSC_PRC: u32 = 1 << 21;
/// Port Link State Change (RW1C).
pub const PORTSC_PLC: u32 = 1 << 22;
/// Port Config Error Change (RW1C).
pub const PORTSC_CEC: u32 = 1 << 23;
/// Combined mask of all RW1C status-change bits in `PORTSC`.
pub const PORTSC_CHANGE_MASK: u32 =
    PORTSC_CSC | PORTSC_PEC | PORTSC_WRC | PORTSC_OCC | PORTSC_PRC | PORTSC_PLC | PORTSC_CEC;

// --- Extended Capability (`USBLEGSUP`) constants ---
/// Extended Capability ID for USB Legacy Support (`USBLEGSUP`).
pub const EXT_CAP_USBLEGSUP: u8 = 1;
/// `USBLEGSUP` bit 16: HC BIOS Owned Semaphore.
pub const USBLEGSUP_BIOS_OWNED: u32 = 1 << 16;
/// `USBLEGSUP` bit 24: HC OS Owned Semaphore.
pub const USBLEGSUP_OS_OWNED: u32 = 1 << 24;
/// `USBLEGCTLSTS` value clearing RW1C SMI status bits `[31:29]` and disabling all legacy SMIs.
pub const USBLEGCTLSTS_CLEAR_SMIS: u32 = 0xE000_0000;

/// USB protocol speed reported in `PORTSC[13:10]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbSpeed {
    /// USB 1.1 Full Speed (12 Mbps, `PSIV = 1`).
    Full,
    /// USB 1.0 Low Speed (1.5 Mbps, `PSIV = 2`).
    Low,
    /// USB 2.0 High Speed (480 Mbps, `PSIV = 3`).
    High,
    /// USB 3.0+ SuperSpeed (5+ Gbps, `PSIV >= 4`).
    Super,
}

impl UsbSpeed {
    /// Decodes `PORTSC[13:10]` (`PSIV`) into a typed [`UsbSpeed`].
    #[must_use]
    pub const fn from_psiv(psiv: u8) -> Option<Self> {
        match psiv {
            1 => Some(Self::Full),
            2 => Some(Self::Low),
            3 => Some(Self::High),
            4..=15 => Some(Self::Super),
            _ => None,
        }
    }

    /// Raw xHCI Slot Context speed ID (`PORTSC[13:10]`).
    #[must_use]
    pub const fn raw_id(self) -> u8 {
        match self {
            Self::Full => 1,
            Self::Low => 2,
            Self::High => 3,
            Self::Super => 4,
        }
    }

    /// Architectural default EP0 MaxPacketSize before reading the Device Descriptor.
    #[must_use]
    pub const fn default_ep0_mps(self) -> u16 {
        match self {
            Self::Low | Self::Full => 8,
            Self::High => 64,
            Self::Super => 512,
        }
    }

    /// Converts USB descriptor `bInterval` into xHCI Endpoint Context `Interval` exponent
    /// (in `125 µs` microframe units, clamped to `0..=15`).
    #[must_use]
    pub const fn xhci_interrupt_interval(self, b_interval: u8) -> u8 {
        match self {
            Self::Low | Self::Full => {
                // Full/Low-speed bInterval is in 1 ms frames = 8 microframes.
                let ms = if b_interval == 0 {
                    1
                } else {
                    b_interval as u32
                };
                let microframes = ms * 8;
                let mut exp = 0u8;
                let mut v = microframes;
                while v > 1 && exp < 15 {
                    v >>= 1;
                    exp += 1;
                }
                if exp < 3 {
                    3
                } else {
                    exp
                }
            }
            Self::High | Self::Super => {
                let raw = b_interval.saturating_sub(1);
                if raw > 15 {
                    15
                } else {
                    raw
                }
            }
        }
    }
}

/// Immutable snapshot of a root-hub port's `PORTSC` register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortStatus {
    raw: u32,
}

impl PortStatus {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self { raw }
    }

    /// Returns `true` if a device is physically connected (`CCS == 1`).
    #[must_use]
    pub const fn is_connected(self) -> bool {
        (self.raw & PORTSC_CCS) != 0
    }

    /// Returns `true` if the port is enabled (`PED == 1`).
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        (self.raw & PORTSC_PED) != 0
    }

    /// Returns `true` if a port reset is currently in progress (`PR == 1`).
    #[must_use]
    pub const fn is_resetting(self) -> bool {
        (self.raw & PORTSC_PR) != 0
    }

    /// Returns `true` if a port reset has completed (`PRC == 1`).
    #[must_use]
    pub const fn reset_completed(self) -> bool {
        (self.raw & PORTSC_PRC) != 0
    }

    /// Decoded port speed (`PORTSC[13:10]`).
    #[must_use]
    pub const fn speed(self) -> Option<UsbSpeed> {
        UsbSpeed::from_psiv(((self.raw >> 10) & 0xF) as u8)
    }

    /// Safe `PORTSC` write value asserting Port Reset (`PR`) while preserving `PP` and zeroing
    /// `PED` and all RW1C change bits.
    #[must_use]
    pub const fn assert_reset_word(self) -> u32 {
        (self.raw & PORTSC_PP) | PORTSC_PR
    }

    /// Safe `PORTSC` write value acknowledging all RW1C status-change bits while preserving `PP`.
    #[must_use]
    pub const fn clear_changes_word(self) -> u32 {
        (self.raw & PORTSC_PP) | PORTSC_CHANGE_MASK
    }
}

/// Architectural xHCI Slot/Endpoint Context byte stride (`HCCPARAMS1.CSZ`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextSize {
    /// Standard 32-byte contexts (`CSZ = 0`, e.g. QEMU `qemu-xhci`).
    Bytes32 = 32,
    /// Extended 64-byte contexts (`CSZ = 1`, e.g. Intel Haswell Surface Pro 3 `8086:9c31`).
    Bytes64 = 64,
}

impl ContextSize {
    /// Context stride in bytes (`32` or `64`).
    #[must_use]
    pub const fn bytes(self) -> usize {
        self as usize
    }
}

/// Immutable parsed xHCI capability parameters discovered from `BAR0` capability registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XhciCaps {
    op_base: usize,
    rt_base: usize,
    db_base: usize,
    max_slots: u8,
    max_ports: u8,
    max_scratchpads: u16,
    context_size: ContextSize,
    xecp_offset: usize,
}

impl XhciCaps {
    /// Reads and validates xHCI Capability Registers from `mmio`.
    pub fn read_from<M: MmioBus>(mmio: &M) -> Result<Self, BusFault> {
        let cap0 = mmio.read_u32(CAP_CAPLENGTH_VERSION)?;
        let op_base = (cap0 & 0xFF) as usize;
        if !(0x20..XHCI_MMIO_SPAN).contains(&op_base) {
            return Err(BusFault::OutOfRange);
        }

        let hcs1 = mmio.read_u32(CAP_HCSPARAMS1)?;
        let max_slots = (hcs1 & 0xFF) as u8;
        let max_ports = ((hcs1 >> 24) & 0xFF) as u8;

        let hcs2 = mmio.read_u32(CAP_HCSPARAMS2)?;
        let sp_hi = (hcs2 >> 21) & 0x1F;
        let sp_lo = (hcs2 >> 27) & 0x1F;
        let max_scratchpads = ((sp_hi << 5) | sp_lo) as u16;

        let hcc1 = mmio.read_u32(CAP_HCCPARAMS1)?;
        let context_size = if (hcc1 & (1 << 2)) != 0 {
            ContextSize::Bytes64
        } else {
            ContextSize::Bytes32
        };
        let xecp_offset = (((hcc1 >> 16) & 0xFFFF) as usize) * 4;

        let db_base = (mmio.read_u32(CAP_DBOFF)? & !0x3) as usize;
        let rt_base = (mmio.read_u32(CAP_RTSOFF)? & !0x1F) as usize;
        if db_base >= XHCI_MMIO_SPAN || rt_base >= XHCI_MMIO_SPAN {
            return Err(BusFault::OutOfRange);
        }

        Ok(Self {
            op_base,
            rt_base,
            db_base,
            max_slots,
            max_ports,
            max_scratchpads,
            context_size,
            xecp_offset,
        })
    }

    /// Maximum device slots supported by hardware (`HCSPARAMS1.MaxSlots`).
    #[must_use]
    pub const fn max_slots(self) -> u8 {
        self.max_slots
    }

    /// Number of root-hub ports (`HCSPARAMS1.MaxPorts`).
    #[must_use]
    pub const fn max_ports(self) -> u8 {
        self.max_ports
    }

    /// Required scratchpad buffer count (`HCSPARAMS2.MaxScratchpadBufs`).
    #[must_use]
    pub const fn max_scratchpads(self) -> u16 {
        self.max_scratchpads
    }

    /// Architectural Device/Input context stride (`Bytes32` or `Bytes64`).
    #[must_use]
    pub const fn context_size(self) -> ContextSize {
        self.context_size
    }

    /// Byte offset of the first Extended Capability (`0` if absent).
    #[must_use]
    pub const fn xecp_offset(self) -> usize {
        self.xecp_offset
    }

    /// Byte offset of operational register `reg`.
    #[must_use]
    pub const fn op(self, reg: usize) -> usize {
        self.op_base + reg
    }

    /// Byte offset of runtime register `reg`.
    #[must_use]
    pub const fn rt(self, reg: usize) -> usize {
        self.rt_base + reg
    }

    /// Byte offset of Doorbell register for `slot_id` (`0` = Command Ring, `1..` = Device Slot).
    #[must_use]
    pub const fn doorbell(self, slot_id: u8) -> usize {
        self.db_base + (slot_id as usize) * 4
    }

    /// Byte offset of `PORTSC` for 1-based root-hub port `port_id`.
    #[must_use]
    pub const fn portsc(self, port_id: u8) -> Option<usize> {
        if port_id == 0 || port_id > self.max_ports {
            return None;
        }
        Some(self.op_base + OP_PORTSC_BASE + ((port_id - 1) as usize) * OP_PORT_STRIDE)
    }
}
