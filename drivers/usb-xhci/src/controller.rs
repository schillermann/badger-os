//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap xHCI 1.0/1.1 Host Controller and
//! USB HID Boot Protocol Keyboard/Mouse polling driver ([`XhciHidDriver`]).
//!
//! Real-hardware bring-up features (Surface Pro 3 Intel 8 Series `8086:9c31` + QEMU `qemu-xhci`):
//! - ACPI/PCIe `USBLEGSUP` BIOS-to-OS ownership handoff
//! - Dynamic 32-byte (`CSZ=0`) and 64-byte (`CSZ=1`) Slot/Endpoint Context strides
//! - Scratchpad Buffer Array allocation (`HCSPARAMS2.MaxScratchpadBufs`)
//! - Full-Speed `bMaxPacketSize0` `EvaluateContext` update before Configuration Descriptor reads
//! - Batched composite multi-interface `ConfigureEndpoint` + post-enumeration Interrupt-IN arming
//! - Ordered TRB writes (DW0..DW2 fenced strictly before DW3 Cycle bit) & pure Event Ring polling

#![forbid(unsafe_code)]

use core::fmt;

use badger_compositor::{InputEvent, MAX_GAMEPADS};
use badger_dma::{DmaAddress, PAGE_SIZE};
use badger_x86_64::{BusFault, MmioBus, NanoClock};

use crate::gamepad::{GamepadReportLayout, UsbHidGamepad, HID_GAMEPAD_MAX_REPORT_LEN};
use crate::hid::{
    HidLayout, UsbHidEvent, UsbHidKeyboard, UsbHidMouse, HID_BOOT_KBD_REPORT_LEN,
    HID_BOOT_MOUSE_MIN_LEN,
};
use crate::regs::{
    PortStatus, UsbSpeed, XhciCaps, CRCR_RCS, ERDP_EHB, EXT_CAP_USBLEGSUP, OP_CONFIG, OP_CRCR_HI,
    OP_CRCR_LO, OP_DCBAAP_HI, OP_DCBAAP_LO, OP_USBCMD, OP_USBSTS, PORTSC_PP, RT_IR0_ERDP_HI,
    RT_IR0_ERDP_LO, RT_IR0_ERSTBA_HI, RT_IR0_ERSTBA_LO, RT_IR0_ERSTSZ, RT_IR0_IMAN, USBCMD_HCRST,
    USBCMD_RS, USBLEGCTLSTS_CLEAR_SMIS, USBLEGSUP_BIOS_OWNED, USBLEGSUP_OS_OWNED, USBSTS_CNR,
    USBSTS_HCH,
};
use crate::trb::{
    parse_hid_boot_interfaces, parse_hub_interface, DeviceRoute, HidBootInterface, HidDeviceKind,
    HubInterface, InputContext, ParsedHidConfig, SetupTransferType, Trb, UsbSetupPacket,
    XhciDmaPool, XhciEvent, COMPLETION_SHORT_PACKET, COMPLETION_SUCCESS, MAX_CONFIG_HID_INTERFACES,
    TRB_BYTES,
};

/// Total 4 KiB DMA pages required by [`XhciHidDriver`] (`60 × 4 KiB = 240 KiB`).
pub const XHCI_DMA_PAGES: usize = 60;

/// Maximum USB slots enabled in `CONFIG.MaxSlotsEn` (non-HID slots are disabled and recycled).
const MAX_CONFIG_SLOTS: u8 = 16;
/// Maximum simultaneously active USB devices (hubs + keyboards + mice + up to 4 gamepads).
const MAX_ACTIVE_SLOTS: usize = 8;
/// Maximum simultaneously active HID Interrupt-IN endpoints (keyboard/mouse + up to 4 gamepads).
pub const MAX_HID_ENDPOINTS: usize = 8;
/// Maximum Intel/xHCI scratchpad buffer pages supported (`Pages 27..59`).
const MAX_SCRATCHPAD_PAGES: usize = 32;

/// Number of 16-byte TRB slots per ring (`64 × 16 B = 1024 B`; index 63 is the Link TRB).
const RING_TRB_COUNT: usize = 64;
const RING_USABLE_TRBS: usize = RING_TRB_COUNT - 1;

// --- Fixed zero-overlap 4 KiB DMA page layout ---
const PAGE_TABLES: usize = 0;
const PAGE_RINGS: usize = 1;
const PAGE_STAGING: usize = 2;
const PAGE_DEV_CTX_BASE: usize = 3; // Pages 3..11 (8 pages)
const PAGE_EP0_RING_BASE: usize = 11; // Pages 11..19 (8 pages)
const PAGE_HID_EP_BASE: usize = 19; // Pages 19..27 (8 pages)
const PAGE_SCRATCHPAD_BASE: usize = 27; // Pages 27..59 (32 pages)

// Intra-page offsets (all >= 64-byte aligned per xHCI specification)
const OFF_DCBAA: usize = 0x000;
const OFF_ERST: usize = 0x800;
const OFF_SCRATCHPAD_ARRAY: usize = 0xC00;
const OFF_CMD_RING: usize = 0x000;
const OFF_EVENT_RING: usize = 0x800;
const OFF_CTRL_DATA: usize = 0xC00;
const OFF_HID_RING: usize = 0x000;
const OFF_HID_REPORT: usize = 0x800;
/// Number of pre-armed Interrupt-IN Transfer TRBs per HID endpoint (`8 × 64 B = 512 B` in
/// `OFF_HID_REPORT..0xA00`), ensuring 80+ ms of hardware buffering so rapid button taps (e.g.
/// `B9` Reset) are never dropped during full-viewport HiDPI repaints.
const HID_PIPELINE_DEPTH: usize = 8;
const CTRL_DATA_CAPACITY: usize = 512;

// Timeouts & USB 2.0/xHCI settle delays (nanoseconds)
const HANDOFF_TIMEOUT_NS: u64 = 1_000_000_000;
const RESET_TIMEOUT_NS: u64 = 500_000_000;
const PORT_RESET_TIMEOUT_NS: u64 = 250_000_000;
const CMD_TIMEOUT_NS: u64 = 250_000_000;
const ROOT_PORT_SETTLE_NS: u64 = 100_000_000;
const HUB_CONNECT_DEBOUNCE_NS: u64 = 100_000_000;
const HUB_RESET_RECOVERY_NS: u64 = 15_000_000;
const SET_ADDRESS_RECOVERY_NS: u64 = 5_000_000;
const CTRL_RETRY_DELAY_NS: u64 = 25_000_000;

// USB 2.0 Hub Class Feature Selectors & Port Status Bits (USB 2.0 §11.24.2)
const HUB_FEAT_PORT_RESET: u16 = 4;
const HUB_FEAT_PORT_POWER: u16 = 8;
const HUB_FEAT_C_PORT_CONNECTION: u16 = 16;
const HUB_FEAT_C_PORT_RESET: u16 = 20;
const HUB_PORT_STAT_CONNECTION: u16 = 1 << 0;
const HUB_PORT_STAT_ENABLE: u16 = 1 << 1;
const HUB_PORT_STAT_RESET: u16 = 1 << 4;
const HUB_PORT_STAT_LOW_SPEED: u16 = 1 << 9;
const HUB_PORT_STAT_HIGH_SPEED: u16 = 1 << 10;
const HUB_PORT_CHANGE_RESET: u16 = 1 << 4;
const MAX_HUB_PORTS: u8 = 15;

/// Immutable parsed USB 2.0 Hub Descriptor header (`bNbrPorts`, `TTT`, `bPwrOn2PwrGood`).
#[derive(Clone, Copy, Debug)]
struct HubDescriptor {
    num_ports: u8,
    ttt: u8,
    pwr_on_ns: u64,
}

impl HubDescriptor {
    fn from_bytes(raw: &[u8; 9]) -> Option<Self> {
        let num_ports = raw[2].min(MAX_HUB_PORTS);
        if num_ports == 0 {
            return None;
        }
        let hub_chars = u16::from_le_bytes([raw[3], raw[4]]);
        let ttt = ((hub_chars >> 5) & 0x03) as u8;
        let pwr_on_ns = u64::from(raw[5])
            .saturating_mul(2_000_000)
            .clamp(20_000_000, 100_000_000);
        Some(Self {
            num_ports,
            ttt,
            pwr_on_ns,
        })
    }
}

/// Typed initialization fault returned by [`XhciHidDriver::probe_and_init`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XhciFault {
    Bus(BusFault),
    MisalignedDma,
    ControllerHaltTimeout,
    ControllerResetTimeout,
    ControllerStartTimeout,
    ScratchpadLimitExceeded { required: u16, supported: usize },
}

impl fmt::Display for XhciFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(err) => write!(f, "xHCI MMIO/DMA bus fault: {err}"),
            Self::MisalignedDma => f.write_str("xHCI DMA page not 4 KiB aligned"),
            Self::ControllerHaltTimeout => f.write_str("xHCI controller halt timed out"),
            Self::ControllerResetTimeout => f.write_str("xHCI controller reset timed out"),
            Self::ControllerStartTimeout => f.write_str("xHCI controller start timed out"),
            Self::ScratchpadLimitExceeded {
                required,
                supported,
            } => write!(
                f,
                "xHCI requires {required} scratchpad pages (driver supports {supported})"
            ),
        }
    }
}

impl From<BusFault> for XhciFault {
    fn from(value: BusFault) -> Self {
        Self::Bus(value)
    }
}

/// Producer TRB ring state (Command Ring, EP0 Ring, or HID Interrupt-IN Ring).
#[derive(Clone, Copy, Debug)]
struct ProducerRing {
    page: usize,
    offset: usize,
    enqueue: usize,
    cycle: bool,
}

impl ProducerRing {
    const fn new(page: usize, offset: usize) -> Self {
        Self {
            page,
            offset,
            enqueue: 0,
            cycle: true,
        }
    }

    const fn page(&self) -> usize {
        self.page
    }

    const fn cycle(&self) -> bool {
        self.cycle
    }

    fn base_phys<P: XhciDmaPool>(&self, dma: &P) -> Result<u64, BusFault> {
        Ok(dma.page_phys(self.page)?.raw() + self.offset as u64)
    }

    /// Writes `trb` into the current enqueue slot with DW0..DW2 fenced strictly before DW3
    /// (carrying the Cycle bit per xHCI 1.1 §4.9.2), inserting a Toggle-Cycle `Link` TRB at wrap.
    fn push<P: XhciDmaPool>(&mut self, dma: &mut P, trb: Trb) -> Result<u64, BusFault> {
        let trb_off = self.offset + self.enqueue * TRB_BYTES;
        let trb_phys = dma.page_phys(self.page)?.raw() + trb_off as u64;
        Self::write_ordered_trb(dma, self.page, trb_off, trb)?;
        self.enqueue += 1;
        if self.enqueue == RING_USABLE_TRBS {
            let link_off = self.offset + RING_USABLE_TRBS * TRB_BYTES;
            let link = Trb::link_toggle_cycle(self.base_phys(dma)?, self.cycle);
            Self::write_ordered_trb(dma, self.page, link_off, link)?;
            self.enqueue = 0;
            self.cycle = !self.cycle;
        }
        Ok(trb_phys)
    }

    fn write_ordered_trb<P: XhciDmaPool>(
        dma: &mut P,
        page: usize,
        offset: usize,
        trb: Trb,
    ) -> Result<(), BusFault> {
        let raw = trb.to_bytes();
        // Publish parameter & status dwords (0..12) before control/cycle dword (12..16).
        dma.write_bytes(page, offset, &raw[..12])?;
        dma.write_bytes(page, offset + 12, &raw[12..])
    }
}

/// Consumer Event Ring state tracking Interrupter 0's dequeue index and Cycle bit.
#[derive(Clone, Copy, Debug)]
struct EventRing {
    dequeue: usize,
    cycle: bool,
}

impl EventRing {
    const fn new() -> Self {
        Self {
            dequeue: 0,
            cycle: true,
        }
    }

    fn dequeue_phys<P: XhciDmaPool>(&self, dma: &P) -> Result<u64, BusFault> {
        Ok(dma.page_phys(PAGE_RINGS)?.raw()
            + OFF_EVENT_RING as u64
            + (self.dequeue * TRB_BYTES) as u64)
    }

    fn pop<P: XhciDmaPool>(&mut self, dma: &P) -> Result<Option<XhciEvent>, BusFault> {
        let off = OFF_EVENT_RING + self.dequeue * TRB_BYTES;
        let mut raw = [0u8; TRB_BYTES];
        dma.read_bytes(PAGE_RINGS, off, &mut raw)?;
        let trb = Trb::from_bytes(raw);
        if !trb.matches_cycle(self.cycle) {
            return Ok(None);
        }
        self.dequeue += 1;
        if self.dequeue == RING_TRB_COUNT {
            self.dequeue = 0;
            self.cycle = !self.cycle;
        }
        Ok(Some(trb.decode_event()))
    }
}

/// Cohesive 2-field Interrupt-IN transfer ring + 8-slot hardware report pipeline cursor.
#[derive(Clone, Copy, Debug)]
struct HidTransferRing {
    ring: ProducerRing,
    rx_head: u8,
}

impl HidTransferRing {
    const fn new(page: usize) -> Self {
        Self {
            ring: ProducerRing::new(page, OFF_HID_RING),
            rx_head: 0,
        }
    }

    const fn page(&self) -> usize {
        self.ring.page()
    }

    fn base_phys<P: XhciDmaPool>(&self, dma: &P) -> Result<u64, BusFault> {
        self.ring.base_phys(dma)
    }

    const fn report_offset(slot: u8) -> usize {
        OFF_HID_REPORT + (slot as usize) * HID_GAMEPAD_MAX_REPORT_LEN
    }

    fn advance_rx_slot(&mut self) -> u8 {
        let completed = self.rx_head;
        self.rx_head = ((usize::from(completed) + 1) % HID_PIPELINE_DEPTH) as u8;
        completed
    }
}

/// Active HID Interrupt-IN endpoint wired to its dedicated transfer ring & 8-slot pipeline
/// (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct ActiveHidEndpoint {
    slot_id: u8,
    dci: u8,
    kind: HidDeviceKind,
    report_len: u16,
    rx: HidTransferRing,
}

impl ActiveHidEndpoint {
    const fn new(slot_id: u8, iface: HidBootInterface, ep_idx: usize) -> Self {
        let mps = iface.max_packet_size();
        let max_len = match iface.kind() {
            HidDeviceKind::Keyboard | HidDeviceKind::Mouse => 8,
            HidDeviceKind::Gamepad => HID_GAMEPAD_MAX_REPORT_LEN as u16,
        };
        let report_len = if mps < max_len { mps } else { max_len };
        Self {
            slot_id,
            dci: iface.dci(),
            kind: iface.kind(),
            report_len,
            rx: HidTransferRing::new(PAGE_HID_EP_BASE + ep_idx),
        }
    }
}

/// Fixed collection of up to `MAX_HID_ENDPOINTS` active Boot HID Interrupt-IN endpoints.
#[derive(Clone, Copy, Debug)]
struct HidEndpoints {
    slots: [Option<ActiveHidEndpoint>; MAX_HID_ENDPOINTS],
    count: usize,
}

impl HidEndpoints {
    const fn new() -> Self {
        Self {
            slots: [None; MAX_HID_ENDPOINTS],
            count: 0,
        }
    }

    const fn count(&self) -> usize {
        self.count
    }

    const fn remaining(&self) -> usize {
        MAX_HID_ENDPOINTS - self.count
    }

    fn push(&mut self, ep: ActiveHidEndpoint) -> Option<usize> {
        if self.count >= MAX_HID_ENDPOINTS {
            return None;
        }
        let idx = self.count;
        self.slots[idx] = Some(ep);
        self.count += 1;
        Some(idx)
    }

    fn find_index(&self, slot_id: u8, dci: u8) -> Option<usize> {
        self.slots
            .iter()
            .take(self.count)
            .position(|slot| slot.is_some_and(|ep| ep.slot_id == slot_id && ep.dci == dci))
    }
}

/// Small zero-heap FIFO queue holding decoded [`UsbHidEvent`] values (e.g. multi-key reports).
#[derive(Clone, Copy, Debug)]
struct HidEventQueue {
    items: [Option<UsbHidEvent>; 16],
    head: usize,
    tail: usize,
    len: usize,
}

impl HidEventQueue {
    const fn new() -> Self {
        Self {
            items: [None; 16],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    fn push(&mut self, event: UsbHidEvent) {
        if self.len >= self.items.len() {
            return;
        }
        self.items[self.tail] = Some(event);
        self.tail = (self.tail + 1) % self.items.len();
        self.len += 1;
    }

    fn pop(&mut self) -> Option<UsbHidEvent> {
        if self.len == 0 {
            return None;
        }
        let item = self.items[self.head].take();
        self.head = (self.head + 1) % self.items.len();
        self.len -= 1;
        item
    }
}

/// One registered USB HID Gamepad bound to its `(slot_id, dci)` endpoint and `pad_id` (`0..4`).
#[derive(Clone, Copy, Debug)]
struct GamepadSlot {
    slot_id: u8,
    dci: u8,
    pad_id: u8,
    decoder: UsbHidGamepad,
}

/// Fixed-capacity registry of up to `MAX_GAMEPADS` (4) simultaneous USB HID gamepads.
#[derive(Clone, Copy, Debug)]
struct GamepadPool {
    slots: [Option<GamepadSlot>; MAX_GAMEPADS],
    count: usize,
}

impl GamepadPool {
    const fn new() -> Self {
        Self {
            slots: [None; MAX_GAMEPADS],
            count: 0,
        }
    }

    fn register(&mut self, slot_id: u8, dci: u8, layout: GamepadReportLayout) -> Option<u8> {
        if self.count >= MAX_GAMEPADS {
            return None;
        }
        let pad_id = self.count as u8;
        self.slots[self.count] = Some(GamepadSlot {
            slot_id,
            dci,
            pad_id,
            decoder: UsbHidGamepad::with_layout(layout),
        });
        self.count += 1;
        Some(pad_id)
    }

    const fn connected_mask(&self) -> u8 {
        if self.count >= MAX_GAMEPADS {
            0x0F
        } else {
            (1u8 << self.count) - 1
        }
    }

    fn decode(&mut self, slot_id: u8, dci: u8, report: &[u8]) -> Option<InputEvent> {
        for slot in self.slots.iter_mut().take(self.count).flatten() {
            if slot.slot_id == slot_id && slot.dci == dci {
                return slot
                    .decoder
                    .decode_state(slot.pad_id, report)
                    .map(InputEvent::Gamepad);
            }
        }
        None
    }
}

/// Cohesive 4-field USB HID report decoder (Boot Keyboard, Boot Mouse, up to 4 Gamepads) + queue.
#[derive(Clone, Copy, Debug)]
struct HidDecoder {
    keyboard: UsbHidKeyboard,
    mouse: UsbHidMouse,
    gamepads: GamepadPool,
    pending: HidEventQueue,
}

impl HidDecoder {
    const fn new(layout: HidLayout, screen_width: u32, screen_height: u32) -> Self {
        Self {
            keyboard: UsbHidKeyboard::with_layout(layout),
            mouse: UsbHidMouse::new(screen_width, screen_height),
            gamepads: GamepadPool::new(),
            pending: HidEventQueue::new(),
        }
    }

    fn register_gamepad(&mut self, slot_id: u8, dci: u8, layout: GamepadReportLayout) -> bool {
        self.gamepads.register(slot_id, dci, layout).is_some()
    }

    const fn connected_gamepads(&self) -> u8 {
        self.gamepads.connected_mask()
    }

    fn decode(&mut self, slot_id: u8, dci: u8, kind: HidDeviceKind, report: &[u8]) {
        match kind {
            HidDeviceKind::Keyboard if report.len() >= HID_BOOT_KBD_REPORT_LEN => {
                let mut kbd_report = [0u8; HID_BOOT_KBD_REPORT_LEN];
                kbd_report.copy_from_slice(&report[..HID_BOOT_KBD_REPORT_LEN]);
                let mut out = [InputEvent::typed(' '); 6];
                let n = self.keyboard.decode_report(&kbd_report, &mut out);
                for ev in &out[..n] {
                    self.pending.push(UsbHidEvent::Input(*ev));
                }
            }
            HidDeviceKind::Mouse if report.len() >= HID_BOOT_MOUSE_MIN_LEN => {
                if let Some(ev) = self.mouse.decode_report(report) {
                    self.pending.push(ev);
                }
            }
            HidDeviceKind::Gamepad => {
                if let Some(ev) = self.gamepads.decode(slot_id, dci, report) {
                    self.pending.push(UsbHidEvent::Input(ev));
                }
            }
            _ => {}
        }
    }
}

/// Cohesive 4-field xHCI hardware bus substrate (`MMIO`, `DMA`, `NanoClock`, `XhciCaps`).
struct XhciBus<'a, M, P> {
    mmio: M,
    dma: P,
    clock: &'a dyn NanoClock,
    caps: XhciCaps,
}

impl<'a, M: MmioBus, P: XhciDmaPool> XhciBus<'a, M, P> {
    const fn new(mmio: M, dma: P, clock: &'a dyn NanoClock, caps: XhciCaps) -> Self {
        Self {
            mmio,
            dma,
            clock,
            caps,
        }
    }

    fn write_u64_reg(&mut self, lo_off: usize, hi_off: usize, value: u64) -> Result<(), BusFault> {
        self.mmio.write_u32(lo_off, value as u32)?;
        self.mmio.write_u32(hi_off, (value >> 32) as u32)
    }

    const fn input_context(&self) -> InputContext {
        InputContext::new(PAGE_STAGING, self.caps.context_size())
    }
}

/// Pure safe xHCI 1.0/1.1 host controller + HID keyboard/mouse/gamepad polling driver (5 fields).
pub struct XhciHidDriver<'a, M, P> {
    bus: XhciBus<'a, M, P>,
    cmd_ring: ProducerRing,
    event_ring: EventRing,
    endpoints: HidEndpoints,
    decoder: HidDecoder,
}

impl<'a, M: MmioBus, P: XhciDmaPool> XhciHidDriver<'a, M, P> {
    /// Probes xHCI registers, performs BIOS-to-OS `USBLEGSUP` handoff, resets and starts the
    /// controller, enumerates all connected root-hub Boot HID Keyboard & Mouse devices, and arms
    /// their Interrupt-IN rings once enumeration completes.
    pub fn probe_and_init(
        mmio: M,
        mut dma: P,
        clock: &'a dyn NanoClock,
        layout: HidLayout,
        screen_width: u32,
        screen_height: u32,
    ) -> Result<Self, XhciFault> {
        for page in 0..XHCI_DMA_PAGES {
            let phys = dma.page_phys(page)?.raw();
            if phys == 0 || !phys.is_multiple_of(PAGE_SIZE as u64) {
                return Err(XhciFault::MisalignedDma);
            }
        }
        for page in 0..XHCI_DMA_PAGES {
            dma.zero_page(page)?;
        }

        let caps = XhciCaps::read_from(&mmio)?;
        if usize::from(caps.max_scratchpads()) > MAX_SCRATCHPAD_PAGES {
            return Err(XhciFault::ScratchpadLimitExceeded {
                required: caps.max_scratchpads(),
                supported: MAX_SCRATCHPAD_PAGES,
            });
        }

        let mut driver = Self {
            bus: XhciBus::new(mmio, dma, clock, caps),
            cmd_ring: ProducerRing::new(PAGE_RINGS, OFF_CMD_RING),
            event_ring: EventRing::new(),
            endpoints: HidEndpoints::new(),
            decoder: HidDecoder::new(layout, screen_width, screen_height),
        };

        driver.claim_bios_ownership()?;
        driver.halt_and_reset()?;
        driver.configure_rings_and_start()?;
        driver.power_and_settle_root_ports();
        driver.enumerate_root_ports();
        driver.arm_all_hid_endpoints();
        Ok(driver)
    }

    /// Halts the xHCI bus master (`USBCMD.RS = 0`) so no hardware DMA outlives a dropped driver.
    pub fn halt(&mut self) {
        let cmd_reg = self.bus.caps.op(OP_USBCMD);
        if let Ok(cmd) = self.bus.mmio.read_u32(cmd_reg) {
            let _ = self.bus.mmio.write_u32(cmd_reg, cmd & !USBCMD_RS);
        }
    }

    /// Number of active Boot HID Interrupt-IN endpoints discovered across root-hub ports.
    #[must_use]
    pub const fn active_endpoints(&self) -> usize {
        self.endpoints.count()
    }

    /// 4-bit bitmask of connected USB HID gamepads (`bit i = 1` means `pad_id == i` is active).
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.decoder.connected_gamepads()
    }

    /// Parsed hardware capability snapshot (`CSZ`, `MaxPorts`, `MaxScratchpadBufs`).
    #[must_use]
    pub const fn caps(&self) -> XhciCaps {
        self.bus.caps
    }

    /// Current pointer coordinates `(x, y)`.
    #[must_use]
    pub const fn cursor(&self) -> (u32, u32) {
        self.decoder.mouse.cursor()
    }

    /// Synchronizes pointer coordinates with another input source (e.g. PS/2 touchpad).
    pub fn set_cursor(&mut self, x: u32, y: u32) {
        self.decoder.mouse.set_cursor(x, y);
    }

    /// Active USB keyboard layout (`EN` or `DE`).
    #[must_use]
    pub const fn layout(&self) -> HidLayout {
        self.decoder.keyboard.layout()
    }

    /// Switches the active USB keyboard layout (`EN` ↔ `DE`).
    pub fn set_layout(&mut self, layout: HidLayout) {
        self.decoder.keyboard.set_layout(layout);
    }

    /// Polls the xHCI Event Ring for completed Boot HID keyboard/mouse/gamepad reports, re-arms
    /// each completed Interrupt-IN endpoint immediately, and returns the next semantic
    /// [`UsbHidEvent`].
    ///
    /// Drains up to `RING_USABLE_TRBS` (63) Event Ring entries per call so 4 simultaneous 100 Hz
    /// USB gamepads (up to 400 idle reports/s) never leave real input changes stranded for a frame.
    pub fn poll_event(&mut self) -> Option<UsbHidEvent> {
        if let Some(ev) = self.decoder.pending.pop() {
            return Some(ev);
        }
        for _ in 0..RING_USABLE_TRBS {
            let Ok(Some(event)) = self.pop_and_ack_event() else {
                break;
            };
            if let XhciEvent::TransferEvent {
                slot_id,
                endpoint_id,
                completion_code,
                residual,
            } = event
            {
                self.handle_hid_transfer(slot_id, endpoint_id, completion_code, residual);
                if let Some(ev) = self.decoder.pending.pop() {
                    return Some(ev);
                }
            }
        }
        None
    }

    /// Performs the architectural xHCI 1.1 §4.22.1 `USBLEGSUP` BIOS-to-OS ownership handoff.
    fn claim_bios_ownership(&mut self) -> Result<(), XhciFault> {
        let mut offset = self.bus.caps.xecp_offset();
        if offset == 0 {
            return Ok(());
        }
        for _ in 0..32 {
            let Ok(val) = self.bus.mmio.read_u32(offset) else {
                break;
            };
            let cap_id = (val & 0xFF) as u8;
            let next_dwords = ((val >> 8) & 0xFF) as usize;
            if cap_id == EXT_CAP_USBLEGSUP {
                if (val & USBLEGSUP_BIOS_OWNED) != 0 {
                    let _ = self.bus.mmio.write_u32(offset, val | USBLEGSUP_OS_OWNED);
                    let start = self.bus.clock.now_ns();
                    while self.bus.clock.now_ns().saturating_sub(start) < HANDOFF_TIMEOUT_NS {
                        if let Ok(cur) = self.bus.mmio.read_u32(offset) {
                            if (cur & USBLEGSUP_BIOS_OWNED) == 0 {
                                break;
                            }
                        }
                    }
                }
                let _ = self.bus.mmio.write_u32(offset + 4, USBLEGCTLSTS_CLEAR_SMIS);
                break;
            }
            if next_dwords == 0 {
                break;
            }
            offset = offset.saturating_add(next_dwords * 4);
        }
        Ok(())
    }

    fn halt_and_reset(&mut self) -> Result<(), XhciFault> {
        let cmd_reg = self.bus.caps.op(OP_USBCMD);
        let sts_reg = self.bus.caps.op(OP_USBSTS);

        let cmd = self.bus.mmio.read_u32(cmd_reg)?;
        self.bus.mmio.write_u32(cmd_reg, cmd & !USBCMD_RS)?;
        let halt_start = self.bus.clock.now_ns();
        loop {
            if (self.bus.mmio.read_u32(sts_reg)? & USBSTS_HCH) != 0 {
                break;
            }
            if self.bus.clock.now_ns().saturating_sub(halt_start) >= RESET_TIMEOUT_NS {
                return Err(XhciFault::ControllerHaltTimeout);
            }
        }

        self.bus.mmio.write_u32(cmd_reg, USBCMD_HCRST)?;
        let rst_start = self.bus.clock.now_ns();
        loop {
            let cur_cmd = self.bus.mmio.read_u32(cmd_reg)?;
            let cur_sts = self.bus.mmio.read_u32(sts_reg)?;
            if (cur_cmd & USBCMD_HCRST) == 0 && (cur_sts & USBSTS_CNR) == 0 {
                break;
            }
            if self.bus.clock.now_ns().saturating_sub(rst_start) >= RESET_TIMEOUT_NS {
                return Err(XhciFault::ControllerResetTimeout);
            }
        }
        Ok(())
    }

    fn configure_rings_and_start(&mut self) -> Result<(), XhciFault> {
        let max_slots_en = self.bus.caps.max_slots().clamp(1, MAX_CONFIG_SLOTS);
        self.bus
            .mmio
            .write_u32(self.bus.caps.op(OP_CONFIG), u32::from(max_slots_en))?;

        let scratchpads = usize::from(self.bus.caps.max_scratchpads());
        if scratchpads > 0 {
            let sp_array_phys =
                self.bus.dma.page_phys(PAGE_TABLES)?.raw() + OFF_SCRATCHPAD_ARRAY as u64;
            for idx in 0..scratchpads {
                let buf_phys = self.bus.dma.page_phys(PAGE_SCRATCHPAD_BASE + idx)?.raw();
                self.bus.dma.write_bytes(
                    PAGE_TABLES,
                    OFF_SCRATCHPAD_ARRAY + idx * 8,
                    &buf_phys.to_le_bytes(),
                )?;
            }
            self.bus
                .dma
                .write_bytes(PAGE_TABLES, OFF_DCBAA, &sp_array_phys.to_le_bytes())?;
        }

        let dcbaa_phys = self.bus.dma.page_phys(PAGE_TABLES)?.raw() + OFF_DCBAA as u64;
        self.bus.write_u64_reg(
            self.bus.caps.op(OP_DCBAAP_LO),
            self.bus.caps.op(OP_DCBAAP_HI),
            dcbaa_phys,
        )?;

        let cmd_ring_phys = self.cmd_ring.base_phys(&self.bus.dma)?;
        self.bus.write_u64_reg(
            self.bus.caps.op(OP_CRCR_LO),
            self.bus.caps.op(OP_CRCR_HI),
            cmd_ring_phys | CRCR_RCS,
        )?;

        let event_ring_phys = self.bus.dma.page_phys(PAGE_RINGS)?.raw() + OFF_EVENT_RING as u64;
        let mut erst_entry = [0u8; 16];
        erst_entry[0..8].copy_from_slice(&event_ring_phys.to_le_bytes());
        erst_entry[8..12].copy_from_slice(&(RING_TRB_COUNT as u32).to_le_bytes());
        self.bus
            .dma
            .write_bytes(PAGE_TABLES, OFF_ERST, &erst_entry)?;

        let erst_phys = self.bus.dma.page_phys(PAGE_TABLES)?.raw() + OFF_ERST as u64;
        self.bus
            .mmio
            .write_u32(self.bus.caps.rt(RT_IR0_ERSTSZ), 1)?;
        self.bus.write_u64_reg(
            self.bus.caps.rt(RT_IR0_ERDP_LO),
            self.bus.caps.rt(RT_IR0_ERDP_HI),
            event_ring_phys | ERDP_EHB,
        )?;
        self.bus.write_u64_reg(
            self.bus.caps.rt(RT_IR0_ERSTBA_LO),
            self.bus.caps.rt(RT_IR0_ERSTBA_HI),
            erst_phys,
        )?;
        self.bus.mmio.write_u32(self.bus.caps.rt(RT_IR0_IMAN), 1)?;

        self.bus
            .mmio
            .write_u32(self.bus.caps.op(OP_USBCMD), USBCMD_RS)?;
        let start = self.bus.clock.now_ns();
        loop {
            if (self.bus.mmio.read_u32(self.bus.caps.op(OP_USBSTS))? & USBSTS_HCH) == 0 {
                return Ok(());
            }
            if self.bus.clock.now_ns().saturating_sub(start) >= RESET_TIMEOUT_NS {
                return Err(XhciFault::ControllerStartTimeout);
            }
        }
    }

    fn pop_and_ack_event(&mut self) -> Result<Option<XhciEvent>, BusFault> {
        let Some(event) = self.event_ring.pop(&self.bus.dma)? else {
            return Ok(None);
        };
        let next_erdp = self.event_ring.dequeue_phys(&self.bus.dma)?;
        self.bus.write_u64_reg(
            self.bus.caps.rt(RT_IR0_ERDP_LO),
            self.bus.caps.rt(RT_IR0_ERDP_HI),
            next_erdp | ERDP_EHB,
        )?;
        Ok(Some(event))
    }

    fn submit_command(&mut self, trb: Trb) -> Result<Option<(u8, u8)>, BusFault> {
        let cmd_phys = self.cmd_ring.push(&mut self.bus.dma, trb)?;
        self.bus.mmio.write_u32(self.bus.caps.doorbell(0), 0)?;
        let start = self.bus.clock.now_ns();
        while self.bus.clock.now_ns().saturating_sub(start) < CMD_TIMEOUT_NS {
            if let Some(XhciEvent::CommandCompletion {
                slot_id,
                completion_code,
                cmd_trb_phys,
            }) = self.pop_and_ack_event()?
            {
                if cmd_trb_phys == cmd_phys {
                    return Ok(Some((slot_id, completion_code)));
                }
            }
        }
        Ok(None)
    }

    fn power_and_settle_root_ports(&mut self) {
        let mut any_powered_up = false;
        for port_id in 1..=self.bus.caps.max_ports() {
            let Some(portsc_off) = self.bus.caps.portsc(port_id) else {
                continue;
            };
            if let Ok(raw) = self.bus.mmio.read_u32(portsc_off) {
                if (raw & PORTSC_PP) == 0 {
                    let _ = self.bus.mmio.write_u32(portsc_off, PORTSC_PP);
                    any_powered_up = true;
                }
            }
        }
        // Always give external USB 2.0/3.0 hubs (e.g. Anker Aluminum Hub) time to finish
        // post-HCRST connect debounce before scanning PORTSC.CCS.
        let settle = if any_powered_up {
            ROOT_PORT_SETTLE_NS * 2
        } else {
            ROOT_PORT_SETTLE_NS
        };
        self.busy_wait_ns(settle);
    }

    fn enumerate_root_ports(&mut self) {
        let mut active_slot_pool = 0usize;
        for port_id in 1..=self.bus.caps.max_ports() {
            if active_slot_pool >= MAX_ACTIVE_SLOTS || self.endpoints.remaining() == 0 {
                break;
            }
            self.try_enumerate_root_port(port_id, &mut active_slot_pool);
        }
    }

    fn busy_wait_ns(&self, duration_ns: u64) {
        let start = self.bus.clock.now_ns();
        while self.bus.clock.now_ns().saturating_sub(start) < duration_ns {}
    }

    /// Arms all discovered HID Interrupt-IN rings strictly *after* root-port enumeration so
    /// subsequent port commands/EP0 transfers can never discard an armed HID device's TransferEvent.
    fn arm_all_hid_endpoints(&mut self) {
        for idx in 0..self.endpoints.count() {
            if let Some(mut ep) = self.endpoints.slots[idx] {
                let _ = self.arm_initial_hid_pipeline(&mut ep);
                self.endpoints.slots[idx] = Some(ep);
            }
        }
    }

    fn reset_connected_port(&mut self, port_id: u8) -> Option<UsbSpeed> {
        let portsc_off = self.bus.caps.portsc(port_id)?;
        let mut status = PortStatus::new(self.bus.mmio.read_u32(portsc_off).ok()?);
        if !status.is_connected() {
            return None;
        }
        if !status.is_enabled() {
            // Clear stale UEFI status-change bits (including stale PRC) before asserting PR.
            self.bus
                .mmio
                .write_u32(portsc_off, status.clear_changes_word())
                .ok()?;
            self.bus
                .mmio
                .write_u32(portsc_off, status.assert_reset_word())
                .ok()?;
            let start = self.bus.clock.now_ns();
            loop {
                status = PortStatus::new(self.bus.mmio.read_u32(portsc_off).ok()?);
                if !status.is_resetting() && (status.reset_completed() || status.is_enabled()) {
                    break;
                }
                if self.bus.clock.now_ns().saturating_sub(start) >= PORT_RESET_TIMEOUT_NS {
                    return None;
                }
            }
            let _ = self
                .bus
                .mmio
                .write_u32(portsc_off, status.clear_changes_word());
            // USB 2.0 §7.1.7.3 TRSTRCY reset recovery before AddressDevice.
            self.busy_wait_ns(HUB_RESET_RECOVERY_NS);
        }
        if !status.is_enabled() {
            return None;
        }
        status.speed()
    }

    fn try_enumerate_root_port(&mut self, port_id: u8, active_slot_pool: &mut usize) {
        let Some(speed) = self.reset_connected_port(port_id) else {
            return;
        };
        let Some((slot_id, mut ep0_ring)) =
            self.open_addressed_slot(DeviceRoute::root(port_id), speed, *active_slot_pool)
        else {
            return;
        };

        let Some((cfg_buf, total_len)) = self.read_config_descriptor(slot_id, &mut ep0_ring) else {
            self.release_slot(slot_id);
            return;
        };

        let parsed = parse_hid_boot_interfaces(&cfg_buf[..total_len]);
        if parsed.count() > 0 && parsed.config_value() != 0 {
            if self.attach_parsed_hid(
                slot_id,
                DeviceRoute::root(port_id),
                speed,
                &mut ep0_ring,
                &parsed,
            ) {
                *active_slot_pool += 1;
            } else {
                self.release_slot(slot_id);
            }
            return;
        }

        // Single-tier USB 2.0 Hub support (e.g. Anker Aluminum 3-Port USB 3.0 Hub's USB 2.0
        // High-Speed hub carrying Low/Full-Speed HID gamepads, keyboards, and mice).
        if speed != UsbSpeed::Super {
            if let Some(hub) = parse_hub_interface(&cfg_buf[..total_len]) {
                let hub_pool_idx = *active_slot_pool;
                *active_slot_pool += 1;
                if !self.enumerate_usb2_hub(
                    slot_id,
                    port_id,
                    speed,
                    hub,
                    &mut ep0_ring,
                    active_slot_pool,
                ) {
                    self.release_slot(slot_id);
                    *active_slot_pool = hub_pool_idx;
                }
                return;
            }
        }

        self.release_slot(slot_id);
    }

    fn try_enumerate_routed_hid(
        &mut self,
        route: DeviceRoute,
        speed: UsbSpeed,
        active_slot_pool: &mut usize,
    ) -> bool {
        if *active_slot_pool >= MAX_ACTIVE_SLOTS || self.endpoints.remaining() == 0 {
            return false;
        }
        let Some((slot_id, mut ep0_ring)) =
            self.open_addressed_slot(route, speed, *active_slot_pool)
        else {
            return false;
        };
        let Some((cfg_buf, total_len)) = self.read_config_descriptor(slot_id, &mut ep0_ring) else {
            self.release_slot(slot_id);
            return false;
        };
        let parsed = parse_hid_boot_interfaces(&cfg_buf[..total_len]);
        if parsed.count() > 0
            && parsed.config_value() != 0
            && self.attach_parsed_hid(slot_id, route, speed, &mut ep0_ring, &parsed)
        {
            *active_slot_pool += 1;
            true
        } else {
            self.release_slot(slot_id);
            false
        }
    }

    fn open_addressed_slot(
        &mut self,
        route: DeviceRoute,
        speed: UsbSpeed,
        slot_pool_idx: usize,
    ) -> Option<(u8, ProducerRing)> {
        let enable_trb = Trb::enable_slot(self.cmd_ring.cycle());
        let Ok(Some((slot_id, COMPLETION_SUCCESS))) = self.submit_command(enable_trb) else {
            return None;
        };
        if slot_id == 0 {
            return None;
        }
        let dev_ctx_page = PAGE_DEV_CTX_BASE + slot_pool_idx;
        let ep0_page = PAGE_EP0_RING_BASE + slot_pool_idx;
        if self.bus.dma.zero_page(dev_ctx_page).is_err()
            || self.bus.dma.zero_page(ep0_page).is_err()
        {
            self.release_slot(slot_id);
            return None;
        }
        let Ok(dev_ctx_phys) = self.bus.dma.page_phys(dev_ctx_page).map(DmaAddress::raw) else {
            self.release_slot(slot_id);
            return None;
        };
        if self
            .bus
            .dma
            .write_bytes(
                PAGE_TABLES,
                OFF_DCBAA + usize::from(slot_id) * 8,
                &dev_ctx_phys.to_le_bytes(),
            )
            .is_err()
        {
            self.release_slot(slot_id);
            return None;
        }

        let mut ep0_ring = ProducerRing::new(ep0_page, 0);
        let Ok(ep0_ring_phys) = ep0_ring.base_phys(&self.bus.dma) else {
            self.release_slot(slot_id);
            return None;
        };

        let mut ep0_mps = speed.default_ep0_mps();
        if !self.address_device(slot_id, route, speed, ep0_mps, ep0_ring_phys) {
            self.release_slot(slot_id);
            return None;
        }
        // USB 2.0 §9.2.6.3 SetAddress recovery before first EP0 descriptor request.
        self.busy_wait_ns(SET_ADDRESS_RECOVERY_NS);

        // Read the 8-byte Device Descriptor header on all USB 1.x/2.0 devices (required by
        // VIA Labs VL812/VL813 hubs before Configuration Descriptor, and updates Full-Speed MPS0).
        if speed != UsbSpeed::Super {
            let mut dev_hdr = [0u8; 8];
            if self.control_in(
                slot_id,
                &mut ep0_ring,
                UsbSetupPacket::get_device_descriptor(8),
                &mut dev_hdr,
            ) && speed == UsbSpeed::Full
            {
                let reported = u16::from(dev_hdr[7]);
                if matches!(reported, 8 | 16 | 32 | 64) && reported != ep0_mps {
                    ep0_mps = reported;
                    let _ = self.evaluate_ep0_mps(slot_id, ep0_mps, ep0_ring_phys);
                }
            }
        }

        Some((slot_id, ep0_ring))
    }

    fn read_config_descriptor(
        &mut self,
        slot_id: u8,
        ep0_ring: &mut ProducerRing,
    ) -> Option<([u8; CTRL_DATA_CAPACITY], usize)> {
        let mut cfg_hdr = [0u8; 9];
        if !self.control_in(
            slot_id,
            ep0_ring,
            UsbSetupPacket::get_config_descriptor(9),
            &mut cfg_hdr,
        ) {
            self.busy_wait_ns(CTRL_RETRY_DELAY_NS);
            if !self.control_in(
                slot_id,
                ep0_ring,
                UsbSetupPacket::get_config_descriptor(9),
                &mut cfg_hdr,
            ) {
                return None;
            }
        }
        let total_len =
            usize::from(u16::from_le_bytes([cfg_hdr[2], cfg_hdr[3]])).clamp(9, CTRL_DATA_CAPACITY);
        let mut cfg_buf = [0u8; CTRL_DATA_CAPACITY];
        if !self.control_in(
            slot_id,
            ep0_ring,
            UsbSetupPacket::get_config_descriptor(total_len as u16),
            &mut cfg_buf[..total_len],
        ) {
            return None;
        }
        Some((cfg_buf, total_len))
    }

    fn attach_parsed_hid(
        &mut self,
        slot_id: u8,
        route: DeviceRoute,
        speed: UsbSpeed,
        ep0_ring: &mut ProducerRing,
        parsed: &ParsedHidConfig,
    ) -> bool {
        if !self.control_no_data(
            slot_id,
            ep0_ring,
            UsbSetupPacket::set_configuration(parsed.config_value()),
        ) {
            return false;
        }

        // Collect all valid HID interfaces on this device and configure them in ONE batched
        // `ConfigureEndpoint` command so `SlotContext.ContextEntries = max(dci)` never downgrades.
        let limit = parsed.count().min(self.endpoints.remaining());
        let mut staged = [None; MAX_CONFIG_HID_INTERFACES];
        let mut staged_count = 0usize;
        for idx in 0..limit {
            let Some(iface) = parsed.get(idx) else {
                continue;
            };
            if iface.dci() >= 32 {
                continue;
            }
            match iface.kind() {
                HidDeviceKind::Keyboard | HidDeviceKind::Mouse => {
                    let _ = self.control_no_data(
                        slot_id,
                        ep0_ring,
                        UsbSetupPacket::set_protocol_boot(iface.interface_number()),
                    );
                    let _ = self.control_no_data(
                        slot_id,
                        ep0_ring,
                        UsbSetupPacket::set_idle_zero(iface.interface_number()),
                    );
                }
                HidDeviceKind::Gamepad => {
                    let desc_len = usize::from(iface.report_desc_len()).min(CTRL_DATA_CAPACITY);
                    if desc_len == 0 {
                        continue;
                    }
                    let mut desc_buf = [0u8; CTRL_DATA_CAPACITY];
                    if !self.control_in(
                        slot_id,
                        ep0_ring,
                        UsbSetupPacket::get_hid_report_descriptor(
                            iface.interface_number(),
                            desc_len as u16,
                        ),
                        &mut desc_buf[..desc_len],
                    ) {
                        continue;
                    }
                    let Some(layout) =
                        GamepadReportLayout::parse_report_descriptor(&desc_buf[..desc_len])
                    else {
                        continue;
                    };
                    if !self.decoder.register_gamepad(slot_id, iface.dci(), layout) {
                        continue;
                    }
                }
            }
            let ep = ActiveHidEndpoint::new(slot_id, iface, self.endpoints.count() + staged_count);
            if self.bus.dma.zero_page(ep.rx.page()).is_err() {
                continue;
            }
            staged[staged_count] = Some((iface, ep));
            staged_count += 1;
        }
        if staged_count == 0
            || !self.configure_hid_endpoints(slot_id, route, speed, &staged[..staged_count])
        {
            return false;
        }
        for (_, ep) in staged[..staged_count].iter().flatten() {
            let _ = self.endpoints.push(*ep);
        }
        true
    }

    fn enumerate_usb2_hub(
        &mut self,
        hub_slot_id: u8,
        root_port: u8,
        hub_speed: UsbSpeed,
        hub: HubInterface,
        ep0_ring: &mut ProducerRing,
        active_slot_pool: &mut usize,
    ) -> bool {
        if !self.control_no_data(
            hub_slot_id,
            ep0_ring,
            UsbSetupPacket::set_configuration(hub.config_value()),
        ) {
            return false;
        }

        let mut raw_desc = [0u8; 9];
        if !self.control_in(
            hub_slot_id,
            ep0_ring,
            UsbSetupPacket::get_hub_descriptor(9),
            &mut raw_desc,
        ) {
            return false;
        }
        let Some(desc) = HubDescriptor::from_bytes(&raw_desc) else {
            return false;
        };

        if !self.configure_hub_slot(
            hub_slot_id,
            root_port,
            hub_speed,
            hub,
            desc,
            ep0_ring.page(),
        ) {
            return false;
        }

        for hp in 1..=desc.num_ports {
            let _ = self.control_no_data(
                hub_slot_id,
                ep0_ring,
                UsbSetupPacket::set_hub_port_feature(hp, HUB_FEAT_PORT_POWER),
            );
        }
        // Wait bPwrOn2PwrGood + USB 2.0 TATTDB (100 ms) connect debounce for downstream devices.
        self.busy_wait_ns(desc.pwr_on_ns.saturating_add(HUB_CONNECT_DEBOUNCE_NS));

        let mut found_hid = false;
        for hp in 1..=desc.num_ports {
            if *active_slot_pool >= MAX_ACTIVE_SLOTS || self.endpoints.remaining() == 0 {
                break;
            }
            let Some(dev_speed) = self.reset_hub_port(hub_slot_id, ep0_ring, hp) else {
                continue;
            };
            self.busy_wait_ns(HUB_RESET_RECOVERY_NS);
            let needs_tt =
                hub_speed == UsbSpeed::High && matches!(dev_speed, UsbSpeed::Low | UsbSpeed::Full);
            let route = DeviceRoute::behind_hub(root_port, hub_slot_id, hp, needs_tt);
            if self.try_enumerate_routed_hid(route, dev_speed, active_slot_pool) {
                found_hid = true;
            }
        }
        found_hid
    }

    fn reset_hub_port(
        &mut self,
        hub_slot_id: u8,
        ep0_ring: &mut ProducerRing,
        hub_port: u8,
    ) -> Option<UsbSpeed> {
        let mut st = [0u8; 4];
        if !self.control_in(
            hub_slot_id,
            ep0_ring,
            UsbSetupPacket::get_hub_port_status(hub_port),
            &mut st,
        ) {
            return None;
        }
        let port_status = u16::from_le_bytes([st[0], st[1]]);
        if (port_status & HUB_PORT_STAT_CONNECTION) == 0 {
            return None;
        }
        let _ = self.control_no_data(
            hub_slot_id,
            ep0_ring,
            UsbSetupPacket::clear_hub_port_feature(hub_port, HUB_FEAT_C_PORT_CONNECTION),
        );
        if !self.control_no_data(
            hub_slot_id,
            ep0_ring,
            UsbSetupPacket::set_hub_port_feature(hub_port, HUB_FEAT_PORT_RESET),
        ) {
            return None;
        }
        let start = self.bus.clock.now_ns();
        loop {
            if !self.control_in(
                hub_slot_id,
                ep0_ring,
                UsbSetupPacket::get_hub_port_status(hub_port),
                &mut st,
            ) {
                return None;
            }
            let cur_status = u16::from_le_bytes([st[0], st[1]]);
            let cur_change = u16::from_le_bytes([st[2], st[3]]);
            if (cur_status & HUB_PORT_STAT_RESET) == 0
                && ((cur_change & HUB_PORT_CHANGE_RESET) != 0
                    || (cur_status & HUB_PORT_STAT_ENABLE) != 0)
            {
                let _ = self.control_no_data(
                    hub_slot_id,
                    ep0_ring,
                    UsbSetupPacket::clear_hub_port_feature(hub_port, HUB_FEAT_C_PORT_RESET),
                );
                if (cur_status & HUB_PORT_STAT_ENABLE) == 0 {
                    return None;
                }
                return Some(if (cur_status & HUB_PORT_STAT_LOW_SPEED) != 0 {
                    UsbSpeed::Low
                } else if (cur_status & HUB_PORT_STAT_HIGH_SPEED) != 0 {
                    UsbSpeed::High
                } else {
                    UsbSpeed::Full
                });
            }
            if self.bus.clock.now_ns().saturating_sub(start) >= PORT_RESET_TIMEOUT_NS {
                return None;
            }
        }
    }

    fn configure_hub_slot(
        &mut self,
        hub_slot_id: u8,
        root_port: u8,
        speed: UsbSpeed,
        hub: HubInterface,
        desc: HubDescriptor,
        ep0_page: usize,
    ) -> bool {
        let dci = hub.dci();
        if dci >= 32 {
            return false;
        }
        // Use the unused upper half (`OFF_HID_REPORT = 0x800`) of the hub's EP0 DMA page as
        // the Hub Status Change Interrupt-IN ring (zero additional DMA pages required).
        let Ok(intr_ring_phys) = self
            .bus
            .dma
            .page_phys(ep0_page)
            .map(|a| a.raw() + OFF_HID_REPORT as u64)
        else {
            return false;
        };
        let ctx = self.bus.input_context();
        if ctx.clear(&mut self.bus.dma).is_err()
            || ctx
                .set_add_flags(&mut self.bus.dma, 1 | (1u32 << dci))
                .is_err()
            || ctx
                .write_hub_slot_context(
                    &mut self.bus.dma,
                    root_port,
                    speed,
                    dci,
                    desc.num_ports,
                    desc.ttt,
                )
                .is_err()
            || ctx
                .write_interrupt_in_context(
                    &mut self.bus.dma,
                    dci,
                    speed,
                    hub.max_packet_size(),
                    hub.interval(),
                    intr_ring_phys,
                )
                .is_err()
        {
            return false;
        }
        let Ok(input_phys) = ctx.phys_addr(&self.bus.dma) else {
            return false;
        };
        let cmd = Trb::configure_endpoint(input_phys, hub_slot_id, self.cmd_ring.cycle());
        matches!(self.submit_command(cmd), Ok(Some((_, COMPLETION_SUCCESS))))
    }

    fn release_slot(&mut self, slot_id: u8) {
        let disable = Trb::disable_slot(slot_id, self.cmd_ring.cycle());
        let _ = self.submit_command(disable);
        let dcbaa_off = OFF_DCBAA + usize::from(slot_id) * 8;
        let _ = self
            .bus
            .dma
            .write_bytes(PAGE_TABLES, dcbaa_off, &0u64.to_le_bytes());
    }

    fn address_device(
        &mut self,
        slot_id: u8,
        route: DeviceRoute,
        speed: UsbSpeed,
        ep0_mps: u16,
        ep0_ring_phys: u64,
    ) -> bool {
        let ctx = self.bus.input_context();
        if ctx.clear(&mut self.bus.dma).is_err()
            || ctx.set_add_flags(&mut self.bus.dma, 0b11).is_err()
            || ctx
                .write_slot_context_for_route(&mut self.bus.dma, route, speed, 1)
                .is_err()
            || ctx
                .write_ep0_context(&mut self.bus.dma, ep0_mps, ep0_ring_phys)
                .is_err()
        {
            return false;
        }
        let Ok(input_phys) = ctx.phys_addr(&self.bus.dma) else {
            return false;
        };
        let cmd = Trb::address_device(input_phys, slot_id, self.cmd_ring.cycle());
        matches!(self.submit_command(cmd), Ok(Some((_, COMPLETION_SUCCESS))))
    }

    fn evaluate_ep0_mps(&mut self, slot_id: u8, ep0_mps: u16, ep0_ring_phys: u64) -> bool {
        let ctx = self.bus.input_context();
        if ctx.clear(&mut self.bus.dma).is_err()
            || ctx.set_add_flags(&mut self.bus.dma, 1 << 1).is_err()
            || ctx
                .write_ep0_context(&mut self.bus.dma, ep0_mps, ep0_ring_phys)
                .is_err()
        {
            return false;
        }
        let Ok(input_phys) = ctx.phys_addr(&self.bus.dma) else {
            return false;
        };
        let cmd = Trb::evaluate_context(input_phys, slot_id, self.cmd_ring.cycle());
        matches!(self.submit_command(cmd), Ok(Some((_, COMPLETION_SUCCESS))))
    }

    fn configure_hid_endpoints(
        &mut self,
        slot_id: u8,
        route: DeviceRoute,
        speed: UsbSpeed,
        staged: &[Option<(HidBootInterface, ActiveHidEndpoint)>],
    ) -> bool {
        let ctx = self.bus.input_context();
        if ctx.clear(&mut self.bus.dma).is_err() {
            return false;
        }
        let mut add_flags = 1u32; // Slot Context (bit 0)
        let mut max_dci = 1u8;
        for &(iface, ep) in staged.iter().flatten() {
            let dci = iface.dci();
            let Ok(ring_phys) = ep.rx.base_phys(&self.bus.dma) else {
                return false;
            };
            if ctx
                .write_interrupt_in_context(
                    &mut self.bus.dma,
                    dci,
                    speed,
                    iface.max_packet_size(),
                    iface.interval(),
                    ring_phys,
                )
                .is_err()
            {
                return false;
            }
            add_flags |= 1u32 << dci;
            if dci > max_dci {
                max_dci = dci;
            }
        }
        if ctx.set_add_flags(&mut self.bus.dma, add_flags).is_err()
            || ctx
                .write_slot_context_for_route(&mut self.bus.dma, route, speed, max_dci)
                .is_err()
        {
            return false;
        }
        let Ok(input_phys) = ctx.phys_addr(&self.bus.dma) else {
            return false;
        };
        let cmd = Trb::configure_endpoint(input_phys, slot_id, self.cmd_ring.cycle());
        matches!(self.submit_command(cmd), Ok(Some((_, COMPLETION_SUCCESS))))
    }

    fn control_in(
        &mut self,
        slot_id: u8,
        ep0: &mut ProducerRing,
        setup: UsbSetupPacket,
        dst: &mut [u8],
    ) -> bool {
        if dst.is_empty() || dst.len() > CTRL_DATA_CAPACITY {
            return false;
        }
        // Clear staging buffer before every control IN so short descriptors cannot read stale bytes.
        let zeros = [0u8; CTRL_DATA_CAPACITY];
        if self
            .bus
            .dma
            .write_bytes(PAGE_STAGING, OFF_CTRL_DATA, &zeros[..dst.len()])
            .is_err()
        {
            return false;
        }
        let Ok(buf_phys) = self
            .bus
            .dma
            .page_phys(PAGE_STAGING)
            .map(|a| a.raw() + OFF_CTRL_DATA as u64)
        else {
            return false;
        };
        let setup_trb = Trb::setup_stage(setup, SetupTransferType::InData, ep0.cycle());
        if ep0.push(&mut self.bus.dma, setup_trb).is_err() {
            return false;
        }
        let data_trb = Trb::data_stage_in(buf_phys, dst.len() as u16, ep0.cycle());
        if ep0.push(&mut self.bus.dma, data_trb).is_err() {
            return false;
        }
        let status_trb = Trb::status_stage_out(ep0.cycle());
        if ep0.push(&mut self.bus.dma, status_trb).is_err() {
            return false;
        }
        if !self.ring_and_wait_ep0(slot_id) {
            return false;
        }
        self.bus
            .dma
            .read_bytes(PAGE_STAGING, OFF_CTRL_DATA, dst)
            .is_ok()
    }

    fn control_no_data(
        &mut self,
        slot_id: u8,
        ep0: &mut ProducerRing,
        setup: UsbSetupPacket,
    ) -> bool {
        let setup_trb = Trb::setup_stage(setup, SetupTransferType::NoData, ep0.cycle());
        if ep0.push(&mut self.bus.dma, setup_trb).is_err() {
            return false;
        }
        let status_trb = Trb::status_stage_in(ep0.cycle());
        if ep0.push(&mut self.bus.dma, status_trb).is_err() {
            return false;
        }
        self.ring_and_wait_ep0(slot_id)
    }

    fn ring_and_wait_ep0(&mut self, slot_id: u8) -> bool {
        if self
            .bus
            .mmio
            .write_u32(self.bus.caps.doorbell(slot_id), 1)
            .is_err()
        {
            return false;
        }
        let start = self.bus.clock.now_ns();
        while self.bus.clock.now_ns().saturating_sub(start) < CMD_TIMEOUT_NS {
            if let Ok(Some(XhciEvent::TransferEvent {
                slot_id: ev_slot,
                endpoint_id,
                completion_code,
                ..
            })) = self.pop_and_ack_event()
            {
                if ev_slot == slot_id && endpoint_id == 1 {
                    return completion_code == COMPLETION_SUCCESS
                        || completion_code == COMPLETION_SHORT_PACKET;
                }
            }
        }
        false
    }

    fn arm_initial_hid_pipeline(&mut self, ep: &mut ActiveHidEndpoint) -> Result<(), BusFault> {
        let page_phys = self.bus.dma.page_phys(ep.rx.page())?.raw();
        for slot in 0..(HID_PIPELINE_DEPTH as u8) {
            let report_phys = page_phys + HidTransferRing::report_offset(slot) as u64;
            let trb = Trb::normal_in(report_phys, ep.report_len, ep.rx.ring.cycle());
            ep.rx.ring.push(&mut self.bus.dma, trb)?;
        }
        self.bus
            .mmio
            .write_u32(self.bus.caps.doorbell(ep.slot_id), u32::from(ep.dci))
    }

    fn arm_hid_slot(&mut self, ep: &mut ActiveHidEndpoint, slot: u8) -> Result<(), BusFault> {
        let report_phys = self.bus.dma.page_phys(ep.rx.page())?.raw()
            + HidTransferRing::report_offset(slot) as u64;
        let trb = Trb::normal_in(report_phys, ep.report_len, ep.rx.ring.cycle());
        ep.rx.ring.push(&mut self.bus.dma, trb)?;
        self.bus
            .mmio
            .write_u32(self.bus.caps.doorbell(ep.slot_id), u32::from(ep.dci))
    }

    fn handle_hid_transfer(
        &mut self,
        slot_id: u8,
        endpoint_id: u8,
        completion_code: u8,
        residual: u32,
    ) {
        if completion_code != COMPLETION_SUCCESS && completion_code != COMPLETION_SHORT_PACKET {
            // Do not endlessly re-arm a stalled/errored endpoint.
            return;
        }
        let Some(idx) = self.endpoints.find_index(slot_id, endpoint_id) else {
            return;
        };
        let Some(mut ep) = self.endpoints.slots[idx] else {
            return;
        };

        let completed_slot = ep.rx.advance_rx_slot();
        let actual_len = usize::from(ep.report_len).saturating_sub(residual as usize);
        let mut report = [0u8; HID_GAMEPAD_MAX_REPORT_LEN];
        let read_len = actual_len.min(report.len());
        if read_len > 0
            && self
                .bus
                .dma
                .read_bytes(
                    ep.rx.page(),
                    HidTransferRing::report_offset(completed_slot),
                    &mut report[..read_len],
                )
                .is_ok()
        {
            self.decoder
                .decode(ep.slot_id, ep.dci, ep.kind, &report[..read_len]);
        }

        let _ = self.arm_hid_slot(&mut ep, completed_slot);
        self.endpoints.slots[idx] = Some(ep);
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use badger_x86_64::FakeNanoClock;

    use super::*;
    use crate::regs::{
        ContextSize, CAP_CAPLENGTH_VERSION, CAP_DBOFF, CAP_HCCPARAMS1, CAP_HCSPARAMS1,
        CAP_HCSPARAMS2, CAP_RTSOFF, OP_PORTSC_BASE, OP_PORT_STRIDE, PORTSC_CCS, PORTSC_CHANGE_MASK,
        PORTSC_PED, PORTSC_PP, PORTSC_PR, PORTSC_PRC,
    };
    use crate::trb::{
        TRB_TYPE_ADDRESS_DEVICE, TRB_TYPE_COMMAND_COMPLETION, TRB_TYPE_CONFIGURE_ENDPOINT,
        TRB_TYPE_DISABLE_SLOT, TRB_TYPE_ENABLE_SLOT, TRB_TYPE_EVALUATE_CONTEXT,
        TRB_TYPE_TRANSFER_EVENT,
    };

    const FAKE_DMA_BASE: u64 = 0x0100_0000;

    struct FakeDmaBacking {
        pages: [[u8; PAGE_SIZE]; XHCI_DMA_PAGES],
    }

    impl FakeDmaBacking {
        fn new() -> Self {
            Self {
                pages: [[0; PAGE_SIZE]; XHCI_DMA_PAGES],
            }
        }

        fn page_phys(page: usize) -> u64 {
            FAKE_DMA_BASE + (page as u64) * (PAGE_SIZE as u64)
        }

        fn read_phys(&self, phys: u64, dst: &mut [u8]) {
            let rel = (phys - FAKE_DMA_BASE) as usize;
            let page = rel / PAGE_SIZE;
            let off = rel % PAGE_SIZE;
            dst.copy_from_slice(&self.pages[page][off..off + dst.len()]);
        }

        fn write_phys(&mut self, phys: u64, src: &[u8]) {
            let rel = (phys - FAKE_DMA_BASE) as usize;
            let page = rel / PAGE_SIZE;
            let off = rel % PAGE_SIZE;
            self.pages[page][off..off + src.len()].copy_from_slice(src);
        }
    }

    struct SharedFakeDma<'a> {
        backing: &'a RefCell<FakeDmaBacking>,
    }

    impl XhciDmaPool for SharedFakeDma<'_> {
        fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
            if page >= XHCI_DMA_PAGES {
                return Err(BusFault::OutOfRange);
            }
            Ok(DmaAddress::new(FakeDmaBacking::page_phys(page)))
        }

        fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
            let end = offset.checked_add(dst.len()).ok_or(BusFault::OutOfRange)?;
            if page >= XHCI_DMA_PAGES || end > PAGE_SIZE {
                return Err(BusFault::OutOfRange);
            }
            dst.copy_from_slice(&self.backing.borrow().pages[page][offset..end]);
            Ok(())
        }

        fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
            let end = offset.checked_add(src.len()).ok_or(BusFault::OutOfRange)?;
            if page >= XHCI_DMA_PAGES || end > PAGE_SIZE {
                return Err(BusFault::OutOfRange);
            }
            self.backing.borrow_mut().pages[page][offset..end].copy_from_slice(src);
            Ok(())
        }

        fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
            if page >= XHCI_DMA_PAGES {
                return Err(BusFault::OutOfRange);
            }
            self.backing.borrow_mut().pages[page].fill(0);
            Ok(())
        }
    }

    /// Behavioral Intel Haswell-like xHCI MMIO fake (`CSZ=1` 64-byte contexts, 4 scratchpads,
    /// `USBLEGSUP` BIOS ownership handoff, stale `PRC` on Port 1, composite Mouse(DCI 5) +
    /// Keyboard(DCI 3) on Port 1, and a non-HID camera on Port 2).
    struct FakeSurfaceXhciMmio<'a> {
        backing: &'a RefCell<FakeDmaBacking>,
        halted: bool,
        bios_owned: bool,
        leg_handoff_done: bool,
        port_sc: [u32; 4],
        cmd_dequeue: usize,
        ep0_dequeue: [usize; 8],
        ep0_ring_phys: [u64; 8],
        next_slot_id: u8,
        event_enqueue: usize,
        event_cycle: bool,
        kbd_report_phys: u64,
        mouse_report_phys: u64,
        gamepad_report_phys: u64,
        gamepad_rx_slot: usize,
        port3_is_hub: bool,
        hub_port2_reset_done: bool,
        last_child_slot_dw0: u32,
        last_child_slot_dw1: u32,
        last_child_slot_dw2: u32,
        last_hub_slot_dw0: u32,
        last_hub_slot_dw1: u32,
        last_hub_slot_dw2: u32,
        configure_ep_count: usize,
        last_configured_ctx_entries: u8,
        disable_slot_count: usize,
        hid_doorbell_count: usize,
        set_protocol_count: usize,
        evaluate_ctx_count: usize,
    }

    impl<'a> FakeSurfaceXhciMmio<'a> {
        const OP_BASE: usize = 0x80;
        const RT_BASE: usize = 0x2000;
        const DB_BASE: usize = 0x3000;
        const XECP_OFF: usize = 0x1000;

        fn new(backing: &'a RefCell<FakeDmaBacking>) -> Self {
            Self {
                backing,
                halted: false,
                bios_owned: true,
                leg_handoff_done: false,
                port_sc: [
                    // Port 1: Full Speed HID device with stale UEFI PRC=1 set!
                    PORTSC_CCS | PORTSC_PP | PORTSC_PRC | (1 << 10),
                    // Port 2: High Speed non-HID camera (LifeCam) to test slot recycling + deferred arming.
                    PORTSC_CCS | PORTSC_PP | (3 << 10),
                    PORTSC_PP,
                    PORTSC_PP,
                ],
                cmd_dequeue: 0,
                ep0_dequeue: [0; 8],
                ep0_ring_phys: [0; 8],
                next_slot_id: 1,
                event_enqueue: 0,
                event_cycle: true,
                kbd_report_phys: 0,
                mouse_report_phys: 0,
                gamepad_report_phys: 0,
                gamepad_rx_slot: 0,
                port3_is_hub: false,
                hub_port2_reset_done: false,
                last_child_slot_dw0: 0,
                last_child_slot_dw1: 0,
                last_child_slot_dw2: 0,
                last_hub_slot_dw0: 0,
                last_hub_slot_dw1: 0,
                last_hub_slot_dw2: 0,
                configure_ep_count: 0,
                last_configured_ctx_entries: 0,
                disable_slot_count: 0,
                hid_doorbell_count: 0,
                set_protocol_count: 0,
                evaluate_ctx_count: 0,
            }
        }

        fn with_gamepad_on_port3(mut self) -> Self {
            // Port 3: Low Speed Hama / DragonRise 0079:0006 USB HID Gamepad.
            self.port_sc[2] = PORTSC_CCS | PORTSC_PP | (2 << 10);
            self
        }

        fn with_anker_hub_and_gamepad_on_port3(mut self) -> Self {
            // Port 3: High Speed USB 2.0 Hub (Anker Aluminum 3-Port 3.0 Hub), Gamepad on Hub Port 2.
            self.port_sc[2] = PORTSC_CCS | PORTSC_PP | (3 << 10);
            self.port3_is_hub = true;
            self
        }

        fn post_event(&mut self, trb: Trb) {
            let mut raw = trb.to_bytes();
            if self.event_cycle {
                raw[12] |= 1;
            } else {
                raw[12] &= !1;
            }
            let off = OFF_EVENT_RING + self.event_enqueue * TRB_BYTES;
            self.backing.borrow_mut().pages[PAGE_RINGS][off..off + TRB_BYTES].copy_from_slice(&raw);
            self.event_enqueue += 1;
            if self.event_enqueue == RING_TRB_COUNT {
                self.event_enqueue = 0;
                self.event_cycle = !self.event_cycle;
            }
        }

        fn process_command(&mut self) {
            let cmd_off = OFF_CMD_RING + self.cmd_dequeue * TRB_BYTES;
            let cmd_phys = FakeDmaBacking::page_phys(PAGE_RINGS) + cmd_off as u64;
            let mut raw = [0u8; TRB_BYTES];
            raw.copy_from_slice(
                &self.backing.borrow().pages[PAGE_RINGS][cmd_off..cmd_off + TRB_BYTES],
            );
            let trb = Trb::from_bytes(raw);
            self.cmd_dequeue = (self.cmd_dequeue + 1) % RING_USABLE_TRBS;
            let param = u64::from_le_bytes(raw[0..8].try_into().unwrap());
            let mut slot_id = raw[15];

            match trb.trb_type() {
                TRB_TYPE_ENABLE_SLOT => {
                    slot_id = self.next_slot_id;
                    self.next_slot_id += 1;
                }
                TRB_TYPE_ADDRESS_DEVICE => {
                    let mut ptr_bytes = [0u8; 8];
                    self.backing
                        .borrow()
                        .read_phys(param + 2 * 64 + 8, &mut ptr_bytes);
                    self.ep0_ring_phys[usize::from(slot_id)] = u64::from_le_bytes(ptr_bytes) & !0xF;
                    self.ep0_dequeue[usize::from(slot_id)] = 0;
                    if self.port3_is_hub && slot_id == 4 {
                        let mut slot_ctx = [0u8; 12];
                        self.backing.borrow().read_phys(param + 64, &mut slot_ctx);
                        self.last_child_slot_dw0 =
                            u32::from_le_bytes(slot_ctx[0..4].try_into().unwrap());
                        self.last_child_slot_dw1 =
                            u32::from_le_bytes(slot_ctx[4..8].try_into().unwrap());
                        self.last_child_slot_dw2 =
                            u32::from_le_bytes(slot_ctx[8..12].try_into().unwrap());
                    }
                }
                TRB_TYPE_EVALUATE_CONTEXT => {
                    self.evaluate_ctx_count += 1;
                }
                TRB_TYPE_CONFIGURE_ENDPOINT => {
                    self.configure_ep_count += 1;
                    // Read Slot Context DW0..DW2 (index 1 * 64).
                    let mut slot_ctx = [0u8; 12];
                    self.backing.borrow().read_phys(param + 64, &mut slot_ctx);
                    let dw0 = u32::from_le_bytes(slot_ctx[0..4].try_into().unwrap());
                    self.last_configured_ctx_entries = ((dw0 >> 27) & 0x1F) as u8;
                    if self.port3_is_hub && slot_id == 3 {
                        self.last_hub_slot_dw0 = dw0;
                        self.last_hub_slot_dw1 =
                            u32::from_le_bytes(slot_ctx[4..8].try_into().unwrap());
                        self.last_hub_slot_dw2 =
                            u32::from_le_bytes(slot_ctx[8..12].try_into().unwrap());
                    }
                }
                TRB_TYPE_DISABLE_SLOT => {
                    self.disable_slot_count += 1;
                }
                _ => {}
            }

            let evt = Trb::new(
                cmd_phys,
                u32::from(COMPLETION_SUCCESS) << 24,
                (u32::from(TRB_TYPE_COMMAND_COMPLETION) << 10) | (u32::from(slot_id) << 24),
            );
            self.post_event(evt);
        }

        fn process_ep0(&mut self, slot_id: u8) {
            let s = usize::from(slot_id);
            let mut raw = [0u8; TRB_BYTES];
            let setup_phys = self.ep0_ring_phys[s] + (self.ep0_dequeue[s] * TRB_BYTES) as u64;
            self.backing.borrow().read_phys(setup_phys, &mut raw);
            let bm_req_type = raw[0];
            let b_request = raw[1];
            let w_value = u16::from_le_bytes([raw[2], raw[3]]);
            let w_index = u16::from_le_bytes([raw[4], raw[5]]);
            let w_length = u16::from_le_bytes([raw[6], raw[7]]);
            self.ep0_dequeue[s] = (self.ep0_dequeue[s] + 1) % RING_USABLE_TRBS;

            let gamepad_slot = if self.port3_is_hub { 4 } else { 3 };

            if w_length > 0 {
                let data_trb_phys =
                    self.ep0_ring_phys[s] + (self.ep0_dequeue[s] * TRB_BYTES) as u64;
                self.backing.borrow().read_phys(data_trb_phys, &mut raw);
                let data_buf_phys = u64::from_le_bytes(raw[0..8].try_into().unwrap());
                self.ep0_dequeue[s] = (self.ep0_dequeue[s] + 1) % RING_USABLE_TRBS;

                if b_request == 0x06 && w_value == 0x0100 {
                    let mps0 = if slot_id == gamepad_slot { 8 } else { 64 };
                    let dev = [18u8, 1, 0x00, 0x02, 0, 0, 0, mps0];
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &dev[..usize::from(w_length).min(dev.len())]);
                } else if b_request == 0x06 && w_value == 0x0200 && slot_id == 1 {
                    // Intentionally list Mouse (EP 0x82, DCI=5) BEFORE Keyboard (EP 0x81, DCI=3)
                    // to prove batched ConfigureEndpoint preserves max DCI = 5!
                    let cfg: [u8; 59] = [
                        9, 0x02, 59, 0, 2, 1, 0, 0xA0, 50, 9, 0x04, 0, 0, 1, 0x03, 0x01, 0x02, 0,
                        9, 0x21, 0x11, 0x01, 0, 1, 0x22, 52, 0, 7, 0x05, 0x82, 0x03, 8, 0, 8, 9,
                        0x04, 1, 0, 1, 0x03, 0x01, 0x01, 0, 9, 0x21, 0x11, 0x01, 0, 1, 0x22, 63, 0,
                        7, 0x05, 0x81, 0x03, 8, 0, 10,
                    ];
                    let n = usize::from(w_length).min(cfg.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &cfg[..n]);
                } else if b_request == 0x06 && w_value == 0x0200 && slot_id == 2 {
                    // Non-HID Video Camera (Class 0x0E) -> must be cleanly DisableSlot'd!
                    let cam: [u8; 18] = [
                        9, 0x02, 18, 0, 1, 1, 0, 0x80, 50, 9, 0x04, 0, 0, 0, 0x0E, 0x01, 0x00, 0,
                    ];
                    let n = usize::from(w_length).min(cam.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &cam[..n]);
                } else if b_request == 0x06
                    && w_value == 0x0200
                    && self.port3_is_hub
                    && slot_id == 3
                {
                    // Anker Aluminum 3-Port USB 3.0 Hub (USB 2.0 High-Speed Hub, Class 0x09).
                    let hub_cfg: [u8; 25] = [
                        9, 0x02, 25, 0, 1, 1, 0, 0xE0, 50, 9, 0x04, 0, 0, 1, 0x09, 0x00, 0x00, 0,
                        7, 0x05, 0x81, 0x03, 1, 0, 12,
                    ];
                    let n = usize::from(w_length).min(hub_cfg.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &hub_cfg[..n]);
                } else if bm_req_type == 0xA0
                    && b_request == 0x06
                    && w_value == 0x2900
                    && self.port3_is_hub
                    && slot_id == 3
                {
                    // USB 2.0 Hub Descriptor: 4 ports, TTT=1 (bits [6:5] = 0b01 -> 0x0020), PwrOn=10ms.
                    let hub_desc: [u8; 9] = [9, 0x29, 4, 0x29, 0x00, 5, 100, 0x00, 0xFF];
                    let n = usize::from(w_length).min(hub_desc.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &hub_desc[..n]);
                } else if bm_req_type == 0xA3
                    && b_request == 0x00
                    && self.port3_is_hub
                    && slot_id == 3
                {
                    // Hub Port 2 has Low-Speed Hama Gamepad connected; other ports empty.
                    let status: [u8; 4] = if w_index == 2 {
                        if self.hub_port2_reset_done {
                            // PORT_CONNECTION | PORT_ENABLE | PORT_POWER | PORT_LOW_SPEED + C_PORT_RESET
                            let st = (HUB_PORT_STAT_CONNECTION
                                | HUB_PORT_STAT_ENABLE
                                | (1 << 8)
                                | HUB_PORT_STAT_LOW_SPEED)
                                .to_le_bytes();
                            let ch = HUB_PORT_CHANGE_RESET.to_le_bytes();
                            [st[0], st[1], ch[0], ch[1]]
                        } else {
                            let st = (HUB_PORT_STAT_CONNECTION | (1 << 8)).to_le_bytes();
                            [st[0], st[1], 1, 0]
                        }
                    } else {
                        [0, 1, 0, 0]
                    };
                    self.backing.borrow_mut().write_phys(data_buf_phys, &status);
                } else if b_request == 0x06 && w_value == 0x0200 && slot_id == gamepad_slot {
                    // Exact 41-byte Hama / DragonRise 0079:0006 Configuration Descriptor.
                    let pad_cfg: [u8; 41] = [
                        9, 0x02, 41, 0, 1, 1, 0, 0x80, 250, 9, 0x04, 0, 0, 2, 0x03, 0x00, 0x00, 0,
                        9, 0x21, 0x10, 0x01, 33, 1, 0x22, 101, 0, 7, 0x05, 0x81, 0x03, 8, 0, 10, 7,
                        0x05, 0x01, 0x03, 8, 0, 10,
                    ];
                    let n = usize::from(w_length).min(pad_cfg.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &pad_cfg[..n]);
                } else if b_request == 0x06 && w_value == 0x2200 && slot_id == gamepad_slot {
                    // Exact 101-byte Hama / DragonRise 0079:0006 HID Report Descriptor.
                    let rdesc: [u8; 101] = [
                        0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x05,
                        0x15, 0x00, 0x26, 0xff, 0x00, 0x35, 0x00, 0x46, 0xff, 0x00, 0x09, 0x30,
                        0x09, 0x31, 0x09, 0x32, 0x09, 0x32, 0x09, 0x35, 0x81, 0x02, 0x75, 0x04,
                        0x95, 0x01, 0x25, 0x07, 0x46, 0x3b, 0x01, 0x65, 0x14, 0x09, 0x39, 0x81,
                        0x42, 0x65, 0x00, 0x75, 0x01, 0x95, 0x0c, 0x25, 0x01, 0x45, 0x01, 0x05,
                        0x09, 0x19, 0x01, 0x29, 0x0c, 0x81, 0x02, 0x06, 0x00, 0xff, 0x75, 0x01,
                        0x95, 0x08, 0x25, 0x01, 0x45, 0x01, 0x09, 0x01, 0x81, 0x02, 0xc0, 0xa1,
                        0x02, 0x75, 0x08, 0x95, 0x07, 0x46, 0xff, 0x00, 0x26, 0xff, 0x00, 0x09,
                        0x02, 0x91, 0x02, 0xc0, 0xc0,
                    ];
                    let n = usize::from(w_length).min(rdesc.len());
                    self.backing
                        .borrow_mut()
                        .write_phys(data_buf_phys, &rdesc[..n]);
                }
            } else if b_request == 0x0B {
                self.set_protocol_count += 1;
            } else if bm_req_type == 0x23
                && b_request == 0x03
                && w_value == HUB_FEAT_PORT_RESET
                && w_index == 2
                && self.port3_is_hub
                && slot_id == 3
            {
                self.hub_port2_reset_done = true;
            }

            self.ep0_dequeue[s] = (self.ep0_dequeue[s] + 1) % RING_USABLE_TRBS;
            let evt = Trb::new(
                0,
                u32::from(COMPLETION_SUCCESS) << 24,
                (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (1 << 16) | (u32::from(slot_id) << 24),
            );
            self.post_event(evt);
        }

        fn capture_hid_doorbell(&mut self, slot_id: u8, dci: u32) {
            // Assert Port 2 camera was already disabled before any HID doorbell rings (deferred arming!).
            assert_eq!(
                self.disable_slot_count, 1,
                "HID endpoints must be armed strictly after root-port enumeration finishes"
            );
            self.hid_doorbell_count += 1;
            let gamepad_slot = if self.port3_is_hub { 4 } else { 3 };
            let page = if slot_id == gamepad_slot {
                PAGE_HID_EP_BASE + 2
            } else if dci == 5 {
                PAGE_HID_EP_BASE
            } else {
                PAGE_HID_EP_BASE + 1
            };
            let buf_phys = u64::from_le_bytes(
                self.backing.borrow().pages[page][OFF_HID_RING..OFF_HID_RING + 8]
                    .try_into()
                    .unwrap(),
            );
            if slot_id == gamepad_slot {
                self.gamepad_report_phys = buf_phys;
            } else if dci == 3 {
                self.kbd_report_phys = buf_phys;
            } else if dci == 5 {
                self.mouse_report_phys = buf_phys;
            }
        }

        fn inject_gamepad_report(&mut self, report: [u8; 8]) {
            let gamepad_slot = if self.port3_is_hub { 4u32 } else { 3u32 };
            let target_phys = self.gamepad_report_phys
                + (self.gamepad_rx_slot * HID_GAMEPAD_MAX_REPORT_LEN) as u64;
            self.gamepad_rx_slot = (self.gamepad_rx_slot + 1) % HID_PIPELINE_DEPTH;
            self.backing.borrow_mut().write_phys(target_phys, &report);
            self.post_event(Trb::new(
                0,
                u32::from(COMPLETION_SUCCESS) << 24,
                (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (3 << 16) | (gamepad_slot << 24),
            ));
        }

        fn inject_kbd_report(&mut self, report: [u8; 8]) {
            self.backing
                .borrow_mut()
                .write_phys(self.kbd_report_phys, &report);
            self.post_event(Trb::new(
                0,
                u32::from(COMPLETION_SUCCESS) << 24,
                (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (3 << 16) | (1 << 24),
            ));
        }

        fn inject_mouse_report(&mut self, report: [u8; 4]) {
            self.backing
                .borrow_mut()
                .write_phys(self.mouse_report_phys, &report);
            self.post_event(Trb::new(
                0,
                (u32::from(COMPLETION_SHORT_PACKET) << 24) | 4,
                (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (5 << 16) | (1 << 24),
            ));
        }

        fn inject_endpoint_stall(&mut self, dci: u8) {
            // Completion code 6 = Stall Error -> driver must NOT re-arm indefinitely.
            self.post_event(Trb::new(
                0,
                (6u32 << 24) | 8,
                (u32::from(TRB_TYPE_TRANSFER_EVENT) << 10) | (u32::from(dci) << 16) | (1 << 24),
            ));
        }
    }

    impl MmioBus for &mut FakeSurfaceXhciMmio<'_> {
        fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
            let port_base = FakeSurfaceXhciMmio::OP_BASE + OP_PORTSC_BASE;
            if offset >= port_base && offset < port_base + 4 * OP_PORT_STRIDE {
                let idx = (offset - port_base) / OP_PORT_STRIDE;
                return Ok(self.port_sc[idx]);
            }
            Ok(match offset {
                CAP_CAPLENGTH_VERSION => (0x0100 << 16) | (FakeSurfaceXhciMmio::OP_BASE as u32),
                CAP_HCSPARAMS1 => (4u32 << 24) | 32,
                CAP_HCSPARAMS2 => 4u32 << 27,
                CAP_HCCPARAMS1 => ((FakeSurfaceXhciMmio::XECP_OFF as u32 / 4) << 16) | (1 << 2),
                CAP_DBOFF => FakeSurfaceXhciMmio::DB_BASE as u32,
                CAP_RTSOFF => FakeSurfaceXhciMmio::RT_BASE as u32,
                o if o == FakeSurfaceXhciMmio::XECP_OFF => {
                    u32::from(EXT_CAP_USBLEGSUP)
                        | if self.bios_owned {
                            USBLEGSUP_BIOS_OWNED
                        } else {
                            USBLEGSUP_OS_OWNED
                        }
                }
                o if o == FakeSurfaceXhciMmio::OP_BASE + OP_USBCMD => {
                    if self.halted {
                        0
                    } else {
                        USBCMD_RS
                    }
                }
                o if o == FakeSurfaceXhciMmio::OP_BASE + OP_USBSTS && self.halted => USBSTS_HCH,
                _ => 0,
            })
        }

        fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
            let port_base = FakeSurfaceXhciMmio::OP_BASE + OP_PORTSC_BASE;
            if offset >= port_base && offset < port_base + 4 * OP_PORT_STRIDE {
                let idx = (offset - port_base) / OP_PORT_STRIDE;
                if (value & PORTSC_PR) != 0 {
                    // Verify stale PRC was cleared before asserting PR!
                    assert_eq!(
                        self.port_sc[idx] & PORTSC_PRC,
                        0,
                        "stale PORTSC.PRC must be cleared before asserting PR"
                    );
                    let speed_bits = self.port_sc[idx] & (0xF << 10);
                    self.port_sc[idx] =
                        PORTSC_CCS | PORTSC_PED | PORTSC_PP | PORTSC_PRC | speed_bits;
                } else {
                    self.port_sc[idx] &= !(value & PORTSC_CHANGE_MASK);
                }
                return Ok(());
            }

            if offset == FakeSurfaceXhciMmio::XECP_OFF && (value & USBLEGSUP_OS_OWNED) != 0 {
                self.bios_owned = false;
                self.leg_handoff_done = true;
            } else if offset == FakeSurfaceXhciMmio::OP_BASE + OP_USBCMD {
                if (value & USBCMD_HCRST) != 0 {
                    self.halted = true;
                } else {
                    self.halted = (value & USBCMD_RS) == 0;
                }
            } else if offset == FakeSurfaceXhciMmio::DB_BASE {
                self.process_command();
            } else if offset > FakeSurfaceXhciMmio::DB_BASE
                && offset <= FakeSurfaceXhciMmio::DB_BASE + 16
            {
                let slot_id = ((offset - FakeSurfaceXhciMmio::DB_BASE) / 4) as u8;
                if value == 1 {
                    self.process_ep0(slot_id);
                } else {
                    self.capture_hid_doorbell(slot_id, value);
                }
            }
            Ok(())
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
    fn xhci_driver_handles_haswell_64b_batched_composite_hid_stale_prc_deferred_arming_and_stall() {
        let backing = RefCell::new(FakeDmaBacking::new());
        let mut fake_mmio = FakeSurfaceXhciMmio::new(&backing);
        let clock = FakeNanoClock::stepping(0, 1_000);

        let mut driver = XhciHidDriver::probe_and_init(
            &mut fake_mmio,
            SharedFakeDma { backing: &backing },
            &clock,
            HidLayout::DeQwertz,
            2160,
            1440,
        )
        .expect("xHCI init should succeed");

        assert_eq!(driver.caps().context_size(), ContextSize::Bytes64);
        assert_eq!(driver.caps().max_scratchpads(), 4);
        assert_eq!(driver.active_endpoints(), 2);

        // Single batched ConfigureEndpoint preserves ContextEntries = 5 even with DCI 5 before DCI 3.
        assert_eq!(driver.bus.mmio.configure_ep_count, 1);
        assert_eq!(driver.bus.mmio.last_configured_ctx_entries, 5);
        // Non-HID Port 2 camera was disabled cleanly before HID endpoints were armed.
        assert_eq!(driver.bus.mmio.disable_slot_count, 1);
        assert_eq!(driver.bus.mmio.hid_doorbell_count, 2);

        // Verify scratchpad array pointer was written into DCBAA[0].
        let sp_ptr = u64::from_le_bytes(
            backing.borrow().pages[PAGE_TABLES][0..8]
                .try_into()
                .unwrap(),
        );
        assert_eq!(
            sp_ptr,
            FakeDmaBacking::page_phys(PAGE_TABLES) + OFF_SCRATCHPAD_ARRAY as u64
        );

        // Inject USB Boot Keyboard 'a' (usage 0x04) -> emits event and re-arms once.
        driver
            .bus
            .mmio
            .inject_kbd_report([0, 0, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::typed('a')))
        );
        assert_eq!(driver.bus.mmio.hid_doorbell_count, 3);

        // Inject 4-byte ShortPacket USB Boot Mouse click (+15, -5, left down) -> re-arms once.
        driver
            .bus
            .mmio
            .inject_mouse_report([0x01, 15, (-5i8) as u8, 0]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::click(1095, 715)))
        );
        assert_eq!(driver.cursor(), (1095, 715));
        assert_eq!(driver.bus.mmio.hid_doorbell_count, 4);

        // Inject endpoint stall error -> returns None and does NOT re-arm!
        driver.bus.mmio.inject_endpoint_stall(3);
        assert_eq!(driver.poll_event(), None);
        assert_eq!(driver.bus.mmio.hid_doorbell_count, 4);

        // Halt stops bus-master cleanly.
        driver.halt();
        assert!(driver.bus.mmio.halted);
        assert!(driver.bus.mmio.leg_handoff_done);
        assert_eq!(driver.bus.mmio.evaluate_ctx_count, 1);
        assert_eq!(driver.bus.mmio.set_protocol_count, 2);
    }

    #[test]
    fn xhci_driver_enumerates_hama_dragonrise_gamepad_and_decodes_badger_maze_controls() {
        let backing = RefCell::new(FakeDmaBacking::new());
        let mut fake_mmio = FakeSurfaceXhciMmio::new(&backing).with_gamepad_on_port3();
        let clock = FakeNanoClock::stepping(0, 1_000);

        let mut driver = XhciHidDriver::probe_and_init(
            &mut fake_mmio,
            SharedFakeDma { backing: &backing },
            &clock,
            HidLayout::DeQwertz,
            2160,
            1440,
        )
        .expect("xHCI init with gamepad should succeed");

        // Port 1 (Mouse + Keyboard) + Port 3 (Hama DragonRise Gamepad) = 3 active endpoints.
        assert_eq!(driver.active_endpoints(), 3);
        assert_eq!(driver.connected_gamepads(), 0b0001);
        // SET_PROTOCOL(Boot) must ONLY be sent to Boot Keyboard & Mouse, never to the Gamepad.
        assert_eq!(driver.bus.mmio.set_protocol_count, 2);

        // Idle gamepad report emits nothing.
        driver
            .bus
            .mmio
            .inject_gamepad_report([0x7f, 0x7f, 0x87, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]);
        assert_eq!(driver.poll_event(), None);

        // Standard D-Pad Up -> GamepadState(pad=0, DIR_UP, 0).
        driver
            .bus
            .mmio
            .inject_gamepad_report([0x7f, 0x00, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::gamepad(
                badger_compositor::GamepadState::new(0, badger_compositor::GamepadState::DIR_UP, 0)
            )))
        );

        // B10 (Start) -> GamepadState(pad=0, 0, bit 9).
        driver
            .bus
            .mmio
            .inject_gamepad_report([0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x20, 0xc0]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::gamepad(
                badger_compositor::GamepadState::new(0, 0, 1 << 9)
            )))
        );
    }

    #[test]
    fn xhci_driver_enumerates_hama_gamepad_behind_anker_usb2_hub_with_split_tt() {
        let backing = RefCell::new(FakeDmaBacking::new());
        let mut fake_mmio =
            FakeSurfaceXhciMmio::new(&backing).with_anker_hub_and_gamepad_on_port3();
        let clock = FakeNanoClock::stepping(0, 1_000);

        let mut driver = XhciHidDriver::probe_and_init(
            &mut fake_mmio,
            SharedFakeDma { backing: &backing },
            &clock,
            HidLayout::DeQwertz,
            2160,
            1440,
        )
        .expect("xHCI init with Anker hub + gamepad should succeed");

        assert_eq!(driver.active_endpoints(), 3);
        assert_eq!(driver.connected_gamepads(), 0b0001);
        // Verify Hub Slot Context (slot 3): Hub=1 (bit 26), RootPort=3, NumPorts=4, TTT=1.
        assert_ne!(driver.bus.mmio.last_hub_slot_dw0 & (1 << 26), 0);
        assert_eq!((driver.bus.mmio.last_hub_slot_dw1 >> 16) & 0xFF, 3);
        assert_eq!((driver.bus.mmio.last_hub_slot_dw1 >> 24) & 0xFF, 4);
        assert_eq!((driver.bus.mmio.last_hub_slot_dw2 >> 16) & 0x03, 1);

        // Verify Child Gamepad Slot Context (slot 4): RouteString=2, Speed=Low(2), RootPort=3,
        // Split TT ParentHubSlot=3, ParentPort=2.
        assert_eq!(driver.bus.mmio.last_child_slot_dw0 & 0x000F_FFFF, 2);
        assert_eq!((driver.bus.mmio.last_child_slot_dw0 >> 20) & 0xF, 2);
        assert_eq!((driver.bus.mmio.last_child_slot_dw1 >> 16) & 0xFF, 3);
        assert_eq!(driver.bus.mmio.last_child_slot_dw2 & 0xFF, 3);
        assert_eq!((driver.bus.mmio.last_child_slot_dw2 >> 8) & 0xFF, 2);

        // Inject real Hama ANALOG Hat-Switch Right + B10 Start reports behind the hub.
        driver
            .bus
            .mmio
            .inject_gamepad_report([0x80, 0x80, 0x86, 0x80, 0x80, 0x02, 0x00, 0x40]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::gamepad(
                badger_compositor::GamepadState::new(
                    0,
                    badger_compositor::GamepadState::DIR_RIGHT,
                    0
                )
            )))
        );
        driver
            .bus
            .mmio
            .inject_gamepad_report([0x80, 0x80, 0x86, 0x80, 0x80, 0x0f, 0x20, 0x40]);
        assert_eq!(
            driver.poll_event(),
            Some(UsbHidEvent::Input(InputEvent::gamepad(
                badger_compositor::GamepadState::new(0, 0, 1 << 9)
            )))
        );
    }

    #[test]
    fn gamepad_pool_tracks_four_independent_hama_controllers_with_press_and_release() {
        use badger_compositor::GamepadState;

        const HAMA_DRAGONRISE_RDESC: [u8; 101] = [
            0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0xa1, 0x02, 0x75, 0x08, 0x95, 0x05, 0x15, 0x00,
            0x26, 0xff, 0x00, 0x35, 0x00, 0x46, 0xff, 0x00, 0x09, 0x30, 0x09, 0x31, 0x09, 0x32,
            0x09, 0x32, 0x09, 0x35, 0x81, 0x02, 0x75, 0x04, 0x95, 0x01, 0x25, 0x07, 0x46, 0x3b,
            0x01, 0x65, 0x14, 0x09, 0x39, 0x81, 0x42, 0x65, 0x00, 0x75, 0x01, 0x95, 0x0c, 0x25,
            0x01, 0x45, 0x01, 0x05, 0x09, 0x19, 0x01, 0x29, 0x0c, 0x81, 0x02, 0x06, 0x00, 0xff,
            0x75, 0x01, 0x95, 0x08, 0x25, 0x01, 0x45, 0x01, 0x09, 0x01, 0x81, 0x02, 0xc0, 0xa1,
            0x02, 0x75, 0x08, 0x95, 0x07, 0x46, 0xff, 0x00, 0x26, 0xff, 0x00, 0x09, 0x02, 0x91,
            0x02, 0xc0, 0xc0,
        ];

        let layout = GamepadReportLayout::parse_report_descriptor(&HAMA_DRAGONRISE_RDESC)
            .expect("Hama report descriptor should parse");
        let mut pool = GamepadPool::new();
        assert_eq!(pool.connected_mask(), 0);
        for slot in 0..4u8 {
            assert_eq!(pool.register(10 + slot, 3, layout), Some(slot));
        }
        assert_eq!(pool.connected_mask(), 0b1111);
        // 5th gamepad is ignored cleanly (zero-heap cap = 4).
        assert_eq!(pool.register(20, 3, layout), None);

        // Pad 0 presses Up, Pad 2 presses Right + Button 3 (bit 2, mask 0x40 in byte 5 high nibble).
        let ev0 = pool.decode(10, 3, &[0x7f, 0x00, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]);
        assert_eq!(
            ev0,
            Some(InputEvent::gamepad(GamepadState::new(
                0,
                GamepadState::DIR_UP,
                0
            )))
        );
        let ev2 = pool.decode(12, 3, &[0xff, 0x7f, 0x86, 0x7f, 0x7f, 0x4f, 0x00, 0xc0]);
        assert_eq!(
            ev2,
            Some(InputEvent::gamepad(GamepadState::new(
                2,
                GamepadState::DIR_RIGHT,
                1 << 2
            )))
        );
        // Pad 0 releases Up -> emits cleared state so Bomber Badger stops moving immediately.
        let ev0_rel = pool.decode(10, 3, &[0x7f, 0x7f, 0x86, 0x7f, 0x7f, 0x0f, 0x00, 0xc0]);
        assert_eq!(
            ev0_rel,
            Some(InputEvent::gamepad(GamepadState::new(0, 0, 0)))
        );
    }
}
