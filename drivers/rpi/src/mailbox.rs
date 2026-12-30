//! VideoCore Property Tag Mailbox (Channel 8) driver for Raspberry Pi 3 / 4 / 5 with
//! least-privilege tag filtering, retry, and telemetry decorators.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero heap allocation.

use core::fmt;
use core::hint::spin_loop;

use badger_dma::{CacheCoherency, DmaAddress, DmaDirection, DmaFault};

use crate::board::{BusAddressMap, BusMapFault};
use crate::mmio::RpiMmioBus;

/// VideoCore Mailbox 0/1 register byte offsets.
pub mod reg {
    /// Mailbox 0 Read register (VC -> ARM).
    pub const MBOX_READ: usize = 0x00;
    /// Mailbox 0 Status register (bit 31 = FULL, bit 30 = EMPTY).
    pub const MBOX_STATUS: usize = 0x18;
    /// Mailbox 1 Write register (ARM -> VC).
    pub const MBOX_WRITE: usize = 0x20;
    /// Status flag: Mailbox write FIFO is full.
    pub const STATUS_FULL: u32 = 1 << 31;
    /// Status flag: Mailbox read FIFO is empty.
    pub const STATUS_EMPTY: u32 = 1 << 30;
}

/// Property Tags channel (`ARM -> VC`, Channel `8`).
pub const PROPERTY_CHANNEL: u32 = 8;

/// Request code word in a VideoCore property buffer header (`0x0000_0000`).
pub const CODE_REQUEST: u32 = 0x0000_0000;
/// Successful response code word written by VideoCore (`0x8000_0000`).
pub const CODE_RESPONSE_OK: u32 = 0x8000_0000;
/// Error response code word written by VideoCore (`0x8000_0001`).
pub const CODE_RESPONSE_ERR: u32 = 0x8000_0001;
/// Response length flag bit set by VideoCore in each tag header.
pub const TAG_RESPONSE_BIT: u32 = 1 << 31;

/// Maximum 32-bit words in a stack-allocated [`MailboxMessage`].
pub const MAX_MAILBOX_WORDS: usize = 40;

/// Well-known VideoCore Property Tags (Raspberry Pi Firmware Mailbox Property Interface).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PropertyTag {
    /// Get firmware revision (`0x0000_0001`).
    GetFirmwareRevision = 0x0000_0001,
    /// Get board model (`0x0001_0001`).
    GetBoardModel = 0x0001_0001,
    /// Get board revision (`0x0001_0002`).
    GetBoardRevision = 0x0001_0002,
    /// Get ARM memory base & size (`0x0001_0005`).
    GetArmMemory = 0x0001_0005,
    /// Set peripheral power state (`0x0002_8001`).
    SetPowerState = 0x0002_8001,
    /// Get clock rate in Hz (`0x0003_0002`).
    GetClockRate = 0x0003_0002,
    /// Get maximum supported clock rate in Hz (`0x0003_0004`).
    GetMaxClockRate = 0x0003_0004,
    /// Get minimum supported clock rate in Hz (`0x0003_0007`).
    GetMinClockRate = 0x0003_0007,
    /// Get SoC temperature in milli-Celsius (`0x0003_0006`).
    GetTemperature = 0x0003_0006,
    /// Set clock rate in Hz (`0x0003_8002`).
    SetClockRate = 0x0003_8002,
    /// Allocate HDMI/display framebuffer (`0x0004_0001`).
    AllocateBuffer = 0x0004_0001,
    /// Blank or unblank HDMI display (`0x0004_0002`).
    BlankScreen = 0x0004_0002,
    /// Query physical display `(width, height)` (`0x0004_0003`).
    GetPhysicalSize = 0x0004_0003,
    /// Query framebuffer scanline pitch in bytes (`0x0004_0008`).
    GetPitch = 0x0004_0008,
    /// Set physical display `(width, height)` (`0x0004_8003`).
    SetPhysicalSize = 0x0004_8003,
    /// Set virtual framebuffer `(width, height)` (`0x0004_8004`).
    SetVirtualSize = 0x0004_8004,
    /// Set framebuffer bits per pixel (`0x0004_8005`).
    SetDepth = 0x0004_8005,
    /// Set framebuffer pixel order (`0 = BGR`, `1 = RGB`) (`0x0004_8006`).
    SetPixelOrder = 0x0004_8006,
    /// Set framebuffer alpha mode (`0x0004_8007`).
    SetAlphaMode = 0x0004_8007,
    /// Set virtual framebuffer `(x, y)` viewport offset (`0x0004_8009`).
    SetVirtualOffset = 0x0004_8009,
}

impl PropertyTag {
    /// Raw 32-bit VideoCore tag identifier.
    #[must_use]
    pub const fn id(self) -> u32 {
        self as u32
    }

    /// Decodes a raw 32-bit VideoCore tag identifier.
    #[must_use]
    pub const fn from_id(raw: u32) -> Option<Self> {
        match raw {
            0x0000_0001 => Some(Self::GetFirmwareRevision),
            0x0001_0001 => Some(Self::GetBoardModel),
            0x0001_0002 => Some(Self::GetBoardRevision),
            0x0001_0005 => Some(Self::GetArmMemory),
            0x0002_8001 => Some(Self::SetPowerState),
            0x0003_0002 => Some(Self::GetClockRate),
            0x0003_0004 => Some(Self::GetMaxClockRate),
            0x0003_0007 => Some(Self::GetMinClockRate),
            0x0003_0006 => Some(Self::GetTemperature),
            0x0003_8002 => Some(Self::SetClockRate),
            0x0004_0001 => Some(Self::AllocateBuffer),
            0x0004_0002 => Some(Self::BlankScreen),
            0x0004_0003 => Some(Self::GetPhysicalSize),
            0x0004_0008 => Some(Self::GetPitch),
            0x0004_8003 => Some(Self::SetPhysicalSize),
            0x0004_8004 => Some(Self::SetVirtualSize),
            0x0004_8005 => Some(Self::SetDepth),
            0x0004_8006 => Some(Self::SetPixelOrder),
            0x0004_8007 => Some(Self::SetAlphaMode),
            0x0004_8009 => Some(Self::SetVirtualOffset),
            _ => None,
        }
    }
}

/// VideoCore power-domain device identifiers for [`PropertyTag::SetPowerState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum PowerDeviceId {
    /// SD card / EMMC controller (`0`).
    SdCard = 0,
    /// PL011 UART0 (`1`).
    Uart0 = 1,
    /// USB host controller (`3`).
    UsbHcd = 3,
}

/// Desired peripheral power state for [`PropertyTag::SetPowerState`] (replaces naked `bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerState {
    /// Power peripheral off and wait for completion (`0x2`).
    Off,
    /// Power peripheral on and wait for completion (`0x3`).
    On,
}

impl PowerState {
    /// VideoCore `SET_POWER_STATE` request bitfield (`bit 0 = ON`, `bit 1 = WAIT`).
    #[must_use]
    pub const fn request_bits(self) -> u32 {
        match self {
            Self::Off => 0x2,
            Self::On => 0x3,
        }
    }
}

/// VideoCore clock identifiers for [`PropertyTag::GetClockRate`] / [`PropertyTag::SetClockRate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ClockId {
    /// Legacy EMMC clock (`1`).
    Emmc = 1,
    /// PL011 UART clock (`2`).
    Uart = 2,
    /// ARM CPU cluster clock (`3`).
    Arm = 3,
    /// VideoCore VPU core clock (`4`).
    Core = 4,
    /// HDMI pixel clock (`9`).
    Pixel = 9,
    /// BCM2711 / Pi 4 EMMC2 clock (`12`).
    Emmc2 = 12,
}

/// Typed failure produced by VideoCore Property Mailbox operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxFault {
    /// Message buffer is malformed or too small for its declared size.
    MalformedMessage,
    /// Bus address translation failed (alignment or 32-bit range violation).
    BusMap(BusMapFault),
    /// Cache maintenance failed before/after VideoCore DMA handoff.
    Cache(DmaFault),
    /// VideoCore did not accept or respond within the poll spin budget.
    Timeout,
    /// VideoCore returned `CODE_RESPONSE_ERR` (`0x8000_0001`) or an unexpected response code.
    FirmwareRejected(u32),
    /// Property tag is not permitted by [`TagFilteredMailbox`].
    TagNotAllowed(u32),
}

impl fmt::Display for MailboxFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MalformedMessage => f.write_str("malformed VideoCore mailbox property buffer"),
            Self::BusMap(err) => write!(f, "mailbox bus map fault: {err}"),
            Self::Cache(err) => write!(f, "mailbox cache fault: {err}"),
            Self::Timeout => f.write_str("VideoCore mailbox poll timeout"),
            Self::FirmwareRejected(code) => {
                write!(f, "VideoCore rejected property message (code={code:#010x})")
            }
            Self::TagNotAllowed(tag) => {
                write!(f, "VideoCore property tag {tag:#010x} denied by policy")
            }
        }
    }
}

/// 16-byte aligned VideoCore Property Tag message buffer (required by Channel 8 low-4-bit channel
/// multiplexing).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxMessage {
    words: [u32; MAX_MAILBOX_WORDS],
}

impl MailboxMessage {
    /// Constructs a single-tag VideoCore property request message.
    #[must_use]
    pub fn single_tag(tag: PropertyTag, payload: &[u32], response_words: usize) -> Self {
        let value_words = payload.len().max(response_words);
        let total_words = (6 + value_words).min(MAX_MAILBOX_WORDS);
        let mut words = [0_u32; MAX_MAILBOX_WORDS];
        words[0] = (total_words * 4) as u32;
        words[1] = CODE_REQUEST;
        words[2] = tag.id();
        words[3] = (value_words * 4) as u32;
        words[4] = (payload.len() * 4) as u32;
        let copy_len = payload.len().min(MAX_MAILBOX_WORDS - 6);
        words[5..5 + copy_len].copy_from_slice(&payload[..copy_len]);
        words[total_words - 1] = 0; // End tag
        Self { words }
    }

    /// Constructs a [`MailboxMessage`] from pre-encoded 32-bit words (for atomic multi-tag
    /// VideoCore transactions such as HDMI framebuffer allocation).
    #[must_use]
    pub const fn from_raw_words(words: [u32; MAX_MAILBOX_WORDS]) -> Self {
        Self { words }
    }

    /// Declared byte length of this message (`words[0]`).
    #[must_use]
    pub const fn byte_len(&self) -> usize {
        self.words[0] as usize
    }

    /// Primary tag ID stored at `words[2]`.
    #[must_use]
    pub const fn primary_tag_id(&self) -> u32 {
        self.words[2]
    }

    /// Response code word at `words[1]`.
    #[must_use]
    pub const fn response_code(&self) -> u32 {
        self.words[1]
    }

    /// Reads response value word `index` (`words[5 + index]`) if in bounds.
    #[must_use]
    pub const fn value_word(&self, index: usize) -> Option<u32> {
        let slot = 5 + index;
        if slot < MAX_MAILBOX_WORDS {
            Some(self.words[slot])
        } else {
            None
        }
    }

    /// Mutable access to raw 32-bit message words (used by fakes/firmware simulators).
    pub fn words_mut(&mut self) -> &mut [u32; MAX_MAILBOX_WORDS] {
        &mut self.words
    }

    /// Shared access to raw 32-bit message words.
    #[must_use]
    pub const fn words(&self) -> &[u32; MAX_MAILBOX_WORDS] {
        &self.words
    }

    /// Validates basic structural integrity before handing the buffer to VideoCore.
    pub fn validate(&self) -> Result<(), MailboxFault> {
        let bytes = self.byte_len();
        if !(24..=MAX_MAILBOX_WORDS * 4).contains(&bytes) || !bytes.is_multiple_of(4) {
            return Err(MailboxFault::MalformedMessage);
        }
        Ok(())
    }
}

/// Hardware-blind VideoCore Property Tag Mailbox contract.
pub trait PropertyMailbox {
    /// Sends `msg` (located at CPU physical address `phys_addr`) to VideoCore Channel 8 and waits
    /// for its in-place response.
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault>;
}

impl<M: PropertyMailbox + ?Sized> PropertyMailbox for &mut M {
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        (**self).call(phys_addr, msg)
    }
}

/// Concrete VideoCore Property Mailbox driver over [`RpiMmioBus`], [`BusAddressMap`], and
/// [`CacheCoherency`].
pub struct VideoCoreMailbox<B, M, C> {
    bus: B,
    bus_map: M,
    cache: C,
    poll_budget: u32,
}

impl<B, M, C> VideoCoreMailbox<B, M, C> {
    /// Primary code-free constructor binding `bus`, `bus_map`, `cache`, and `poll_budget`.
    #[must_use]
    pub const fn new(bus: B, bus_map: M, cache: C, poll_budget: u32) -> Self {
        Self {
            bus,
            bus_map,
            cache,
            poll_budget,
        }
    }

    /// Shared reference to the underlying [`RpiMmioBus`].
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }
}

impl<B: RpiMmioBus, M: BusAddressMap, C: CacheCoherency> PropertyMailbox
    for VideoCoreMailbox<B, M, C>
{
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        msg.validate()?;
        let bus_addr = self
            .bus_map
            .to_bus_addr(phys_addr, 16)
            .map_err(MailboxFault::BusMap)?;
        let bus_u32 =
            bus_addr
                .as_u32()
                .ok_or(MailboxFault::BusMap(BusMapFault::Exceeds32BitBus(
                    phys_addr,
                )))?;
        let tagged = (bus_u32 & !0x0f_u32) | (PROPERTY_CHANNEL & 0x0f);

        let dma_addr = DmaAddress::new(phys_addr);
        self.cache
            .prepare(dma_addr, msg.byte_len(), DmaDirection::Bidirectional)
            .map_err(MailboxFault::Cache)?;

        // Wait until write FIFO has room
        let mut spins = 0_u32;
        while (self.bus.read_u32(reg::MBOX_STATUS) & reg::STATUS_FULL) != 0 {
            if spins >= self.poll_budget {
                return Err(MailboxFault::Timeout);
            }
            spins += 1;
            spin_loop();
        }
        self.bus.write_u32(reg::MBOX_WRITE, tagged);

        // Poll until matching channel-8 response arrives
        spins = 0;
        loop {
            while (self.bus.read_u32(reg::MBOX_STATUS) & reg::STATUS_EMPTY) != 0 {
                if spins >= self.poll_budget {
                    return Err(MailboxFault::Timeout);
                }
                spins += 1;
                spin_loop();
            }
            let reply = self.bus.read_u32(reg::MBOX_READ);
            if reply == tagged {
                break;
            }
            if spins >= self.poll_budget {
                return Err(MailboxFault::Timeout);
            }
            spins += 1;
        }

        self.cache
            .finish(dma_addr, msg.byte_len(), DmaDirection::Bidirectional)
            .map_err(MailboxFault::Cache)?;

        let code = msg.response_code();
        if code != CODE_RESPONSE_OK {
            return Err(MailboxFault::FirmwareRejected(code));
        }
        Ok(())
    }
}

/// Least-privilege decorator allowing only an explicit allowlist of [`PropertyTag`]s.
pub struct TagFilteredMailbox<M, const N: usize> {
    origin: M,
    allowed: [PropertyTag; N],
}

impl<M, const N: usize> TagFilteredMailbox<M, N> {
    /// Primary code-free constructor confining `origin` strictly to `allowed` tags.
    #[must_use]
    pub const fn new(origin: M, allowed: [PropertyTag; N]) -> Self {
        Self { origin, allowed }
    }

    /// Underlying [`PropertyMailbox`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }

    fn is_allowed(&self, raw_tag: u32) -> bool {
        let mut idx = 0;
        while idx < N {
            if self.allowed[idx].id() == raw_tag {
                return true;
            }
            idx += 1;
        }
        false
    }
}

impl<M: PropertyMailbox, const N: usize> PropertyMailbox for TagFilteredMailbox<M, N> {
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        msg.validate()?;
        let total_words = msg.byte_len() / 4;
        let words = msg.words();
        let mut cursor = 2_usize;
        let mut saw_end_tag = false;
        while cursor < total_words {
            let tag_id = words[cursor];
            if tag_id == 0 {
                saw_end_tag = true;
                break;
            }
            if !self.is_allowed(tag_id) {
                return Err(MailboxFault::TagNotAllowed(tag_id));
            }
            if cursor + 3 > total_words {
                return Err(MailboxFault::MalformedMessage);
            }
            let buf_bytes = words[cursor + 1] as usize;
            let buf_words = buf_bytes.div_ceil(4);
            let next = cursor
                .checked_add(3)
                .and_then(|c| c.checked_add(buf_words))
                .ok_or(MailboxFault::MalformedMessage)?;
            if next > total_words {
                return Err(MailboxFault::MalformedMessage);
            }
            cursor = next;
        }
        if !saw_end_tag {
            return Err(MailboxFault::MalformedMessage);
        }
        self.origin.call(phys_addr, msg)
    }
}

/// Decorator retrying transient [`MailboxFault::Timeout`] responses up to `retries` times.
pub struct RetriedMailbox<M> {
    origin: M,
    retries: u8,
}

impl<M> RetriedMailbox<M> {
    /// Primary code-free constructor wrapping `origin` with `retries` additional attempts.
    #[must_use]
    pub const fn new(origin: M, retries: u8) -> Self {
        Self { origin, retries }
    }

    /// Underlying [`PropertyMailbox`].
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: PropertyMailbox> PropertyMailbox for RetriedMailbox<M> {
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        let original = *msg;
        for _ in 0..self.retries {
            match self.origin.call(phys_addr, msg) {
                Ok(()) => return Ok(()),
                Err(MailboxFault::Timeout) => {
                    *msg = original;
                }
                Err(err) => return Err(err),
            }
        }
        self.origin.call(phys_addr, msg)
    }
}

/// Telemetry decorator counting successful and failed VideoCore mailbox calls.
pub struct CountedMailbox<M> {
    origin: M,
    succeeded: u64,
    failed: u64,
}

impl<M> CountedMailbox<M> {
    /// Primary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self {
            origin,
            succeeded: 0,
            failed: 0,
        }
    }

    /// Number of successful mailbox calls.
    #[must_use]
    pub const fn succeeded(&self) -> u64 {
        self.succeeded
    }

    /// Number of failed/denied mailbox calls.
    #[must_use]
    pub const fn failed(&self) -> u64 {
        self.failed
    }

    /// Shared reference to the underlying mailbox.
    #[must_use]
    pub const fn origin(&self) -> &M {
        &self.origin
    }
}

impl<M: PropertyMailbox> PropertyMailbox for CountedMailbox<M> {
    fn call(&mut self, phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        match self.origin.call(phys_addr, msg) {
            Ok(()) => {
                self.succeeded = self.succeeded.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.failed = self.failed.saturating_add(1);
                Err(err)
            }
        }
    }
}

/// Typed high-level Raspberry Pi firmware query object backed by any [`PropertyMailbox`].
pub struct FirmwareQueries<M> {
    mailbox: M,
    scratch_phys: u64,
}

impl<M> FirmwareQueries<M> {
    /// Primary code-free constructor binding `mailbox` and the 16-byte-aligned `scratch_phys` DMA
    /// address of the caller's mailbox buffer.
    #[must_use]
    pub const fn new(mailbox: M, scratch_phys: u64) -> Self {
        Self {
            mailbox,
            scratch_phys,
        }
    }

    /// Shared reference to the underlying mailbox.
    #[must_use]
    pub const fn mailbox(&self) -> &M {
        &self.mailbox
    }
}

impl<M: PropertyMailbox> FirmwareQueries<M> {
    /// Queries the Raspberry Pi board revision code (e.g., `0x00c0_3114` for Pi 4B 4 GiB).
    pub fn board_revision(&mut self) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetBoardRevision, &[], 1);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(0).ok_or(MailboxFault::MalformedMessage)
    }

    /// Queries the ARM physical memory `(base, size)` in bytes.
    pub fn arm_memory(&mut self) -> Result<(u32, u32), MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetArmMemory, &[], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        let base = msg.value_word(0).ok_or(MailboxFault::MalformedMessage)?;
        let size = msg.value_word(1).ok_or(MailboxFault::MalformedMessage)?;
        Ok((base, size))
    }

    /// Queries the current clock rate in Hz for `clock`.
    pub fn clock_rate_hz(&mut self, clock: ClockId) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetClockRate, &[clock as u32], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }

    /// Queries the maximum firmware-permitted clock rate in Hz for `clock` (`arm_freq` for
    /// [`ClockId::Arm`]).
    pub fn max_clock_rate_hz(&mut self, clock: ClockId) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetMaxClockRate, &[clock as u32], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }

    /// Queries the minimum firmware-permitted clock rate in Hz for `clock` (`arm_freq_min` for
    /// [`ClockId::Arm`]).
    pub fn min_clock_rate_hz(&mut self, clock: ClockId) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetMinClockRate, &[clock as u32], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }

    /// Requests `clock` to run at `hz` (firmware clamps to its permitted range) and returns the
    /// rate actually applied in Hz.
    pub fn set_clock_rate_hz(&mut self, clock: ClockId, hz: u32) -> Result<u32, MailboxFault> {
        let mut msg =
            MailboxMessage::single_tag(PropertyTag::SetClockRate, &[clock as u32, hz, 0], 3);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }

    /// Powers a peripheral on or off via VideoCore `SET_POWER_STATE`.
    pub fn set_power_state(
        &mut self,
        device: PowerDeviceId,
        state: PowerState,
    ) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(
            PropertyTag::SetPowerState,
            &[device as u32, state.request_bits()],
            2,
        );
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }

    /// Queries the SoC temperature in milli-Celsius (e.g., `48_500` = `48.5 °C`).
    pub fn temperature_millic(&mut self) -> Result<u32, MailboxFault> {
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetTemperature, &[0], 2);
        self.mailbox.call(self.scratch_phys, &mut msg)?;
        msg.value_word(1).ok_or(MailboxFault::MalformedMessage)
    }
}

/// First-class deterministic fake [`PropertyMailbox`] simulating Raspberry Pi VideoCore firmware.
pub struct FakeMailbox {
    board_revision: u32,
    arm_mem_size: u32,
    emmc_clock_hz: u32,
    temperature_millic: u32,
    transient_timeouts: u8,
}

impl FakeMailbox {
    /// Primary code-free constructor configuring simulated firmware responses.
    #[must_use]
    pub const fn new(
        board_revision: u32,
        arm_mem_size: u32,
        emmc_clock_hz: u32,
        temperature_millic: u32,
        transient_timeouts: u8,
    ) -> Self {
        Self {
            board_revision,
            arm_mem_size,
            emmc_clock_hz,
            temperature_millic,
            transient_timeouts,
        }
    }

    /// Secondary constructor pre-seeded with realistic Raspberry Pi 4B 1 GiB values.
    #[must_use]
    pub const fn pi4_defaults() -> Self {
        Self::new(0x00a0_3114, 0x3b40_0000, 200_000_000, 46_250, 0)
    }
}

impl PropertyMailbox for FakeMailbox {
    fn call(&mut self, _phys_addr: u64, msg: &mut MailboxMessage) -> Result<(), MailboxFault> {
        msg.validate()?;
        if self.transient_timeouts > 0 {
            self.transient_timeouts -= 1;
            return Err(MailboxFault::Timeout);
        }
        let total_words = msg.byte_len() / 4;
        let words = msg.words_mut();
        let mut cursor = 2usize;
        let mut fb_w = 1280u32;
        let mut fb_h = 720u32;
        let mut fb_vh = 720u32;
        let mut fb_bpp = 32u32;

        while cursor < total_words {
            let tag = words[cursor];
            if tag == 0 {
                break;
            }
            if cursor + 3 > total_words {
                words[1] = CODE_RESPONSE_ERR;
                return Err(MailboxFault::MalformedMessage);
            }
            let buf_bytes = words[cursor + 1] as usize;
            let buf_words = buf_bytes.div_ceil(4);
            let val = cursor + 3;
            if val + buf_words > total_words {
                words[1] = CODE_RESPONSE_ERR;
                return Err(MailboxFault::MalformedMessage);
            }
            match PropertyTag::from_id(tag) {
                Some(PropertyTag::GetFirmwareRevision) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                    words[val] = 0x65a0_2026;
                }
                Some(PropertyTag::GetBoardModel) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                    words[val] = 0x0000_0011;
                }
                Some(PropertyTag::GetBoardRevision) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                    words[val] = self.board_revision;
                }
                Some(PropertyTag::GetArmMemory) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    words[val] = 0x0000_0000;
                    words[val + 1] = self.arm_mem_size;
                }
                Some(PropertyTag::SetPowerState) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    words[val + 1] &= 0x1;
                }
                Some(
                    PropertyTag::GetClockRate
                    | PropertyTag::GetMaxClockRate
                    | PropertyTag::GetMinClockRate,
                ) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    words[val + 1] = self.emmc_clock_hz;
                }
                Some(PropertyTag::SetClockRate) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    self.emmc_clock_hz = words[val + 1];
                }
                Some(PropertyTag::GetTemperature) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    words[val + 1] = self.temperature_millic;
                }
                Some(PropertyTag::GetPhysicalSize) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    words[val] = fb_w;
                    words[val + 1] = fb_h;
                }
                Some(PropertyTag::SetPhysicalSize) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    fb_w = words[val];
                    fb_h = words[val + 1];
                }
                Some(PropertyTag::SetVirtualSize) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    fb_vh = words[val + 1];
                }
                Some(PropertyTag::SetDepth) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                    fb_bpp = words[val];
                }
                Some(
                    PropertyTag::SetPixelOrder
                    | PropertyTag::SetAlphaMode
                    | PropertyTag::BlankScreen,
                ) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                }
                Some(PropertyTag::SetVirtualOffset) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                }
                Some(PropertyTag::AllocateBuffer) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 8;
                    let pitch = fb_w.saturating_mul(fb_bpp / 8);
                    words[val] = 0x4E80_0000; // Realistic BCM2835 bus alias framebuffer address
                    words[val + 1] = pitch.saturating_mul(fb_vh);
                }
                Some(PropertyTag::GetPitch) => {
                    words[cursor + 2] = TAG_RESPONSE_BIT | 4;
                    words[val] = fb_w.saturating_mul(fb_bpp / 8);
                }
                None => {
                    words[1] = CODE_RESPONSE_ERR;
                    return Err(MailboxFault::FirmwareRejected(CODE_RESPONSE_ERR));
                }
            }
            cursor = val + buf_words;
        }
        words[1] = CODE_RESPONSE_OK;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BcmBusAliasMap;
    use badger_dma::FakeCache;

    /// Minimal fake MMIO bus simulating VideoCore echoing the written channel-8 pointer back on READ.
    struct EchoMailboxBus {
        last_write: u32,
    }

    impl EchoMailboxBus {
        const fn new() -> Self {
            Self { last_write: 0 }
        }
    }

    impl RpiMmioBus for EchoMailboxBus {
        fn read_u32(&self, offset: usize) -> u32 {
            match offset {
                reg::MBOX_STATUS => 0, // neither FULL nor EMPTY
                reg::MBOX_READ => self.last_write,
                _ => 0,
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) {
            if offset == reg::MBOX_WRITE {
                self.last_write = value;
            }
        }

        fn aperture_bytes(&self) -> usize {
            0x40
        }
    }

    #[test]
    fn mailbox_decorators_enforce_tag_allowlist_retries_and_telemetry() {
        let fk = FakeMailbox::new(0x00c0_3114, 0x3b40_0000, 200_000_000, 49_000, 1);
        let mut filtered = TagFilteredMailbox::new(
            fk,
            [
                PropertyTag::GetBoardRevision,
                PropertyTag::SetPowerState,
                PropertyTag::GetClockRate,
            ],
        );
        let mut retried = RetriedMailbox::new(&mut filtered as &mut dyn PropertyMailbox, 2);
        let counted = CountedMailbox::new(&mut retried as &mut dyn PropertyMailbox);
        let mut queries = FirmwareQueries::new(counted, 0x0010_0000);

        // First call recovers transparently from 1 transient timeout via RetriedMailbox
        assert_eq!(queries.board_revision().unwrap(), 0x00c0_3114);
        assert_eq!(
            queries
                .set_power_state(PowerDeviceId::SdCard, PowerState::On)
                .unwrap(),
            1
        );
        assert_eq!(queries.clock_rate_hz(ClockId::Emmc2).unwrap(), 200_000_000);

        // Disallowed tag is rejected before reaching VideoCore
        assert_eq!(
            queries.temperature_millic(),
            Err(MailboxFault::TagNotAllowed(
                PropertyTag::GetTemperature.id()
            ))
        );

        assert_eq!(queries.mailbox().succeeded(), 3);
        assert_eq!(queries.mailbox().failed(), 1);
    }

    #[test]
    fn firmware_queries_raise_clock_to_max_rate() {
        let mut queries = FirmwareQueries::new(
            FakeMailbox::new(0x0090_0093, 0x1c00_0000, 1_000_000_000, 45_000, 0),
            0,
        );
        let max = queries.max_clock_rate_hz(ClockId::Arm).unwrap();
        assert_eq!(max, 1_000_000_000);
        assert_eq!(queries.set_clock_rate_hz(ClockId::Arm, max).unwrap(), max);
        assert_eq!(queries.clock_rate_hz(ClockId::Arm).unwrap(), max);
        assert_eq!(queries.min_clock_rate_hz(ClockId::Arm).unwrap(), max);
    }

    #[test]
    fn videocore_mailbox_translates_bus_address_and_maintains_non_coherent_cache() {
        let bus = EchoMailboxBus::new();
        let cache = FakeCache::<8>::new();
        let mut mbox = VideoCoreMailbox::new(bus, BcmBusAliasMap::uncached(), cache, 16);

        let mut msg = MailboxMessage::single_tag(PropertyTag::GetBoardRevision, &[], 1);
        // Simulate firmware having written CODE_RESPONSE_OK into RAM
        msg.words_mut()[1] = CODE_RESPONSE_OK;

        mbox.call(0x0010_0000, &mut msg).unwrap();
        assert_eq!(mbox.bus().last_write, 0xc010_0000 | PROPERTY_CHANNEL);
    }

    #[test]
    fn tag_filtered_mailbox_blocks_multi_tag_smuggling_in_same_buffer() {
        let mut filtered =
            TagFilteredMailbox::new(FakeMailbox::pi4_defaults(), [PropertyTag::GetBoardRevision]);

        // Craft a 2-tag buffer: first tag allowed (GetBoardRevision), second tag disallowed (SetClockRate)
        let mut msg = MailboxMessage::single_tag(PropertyTag::GetBoardRevision, &[], 1);
        let w = msg.words_mut();
        w[0] = 12 * 4; // 12 words total
        w[2] = PropertyTag::GetBoardRevision.id();
        w[3] = 4;
        w[4] = 0;
        w[5] = 0;
        // Smuggled second tag at word 6:
        w[6] = PropertyTag::SetClockRate.id();
        w[7] = 8;
        w[8] = 8;
        w[9] = ClockId::Arm as u32;
        w[10] = 2_400_000_000;
        w[11] = 0; // End tag

        assert_eq!(
            filtered.call(0x0010_0000, &mut msg),
            Err(MailboxFault::TagNotAllowed(PropertyTag::SetClockRate.id()))
        );
    }
}
