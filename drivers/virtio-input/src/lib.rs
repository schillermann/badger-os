//! # `badger-virtio-input`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap VirtIO 1.2 Input driver (Section 5.8),
//! Linux evdev-to-semantic [`InputEvent`] translator (layout-aware [`KeyCap`]s, [`Modifiers`],
//! real `CapsLock`, `AltGr`, and composable keymap decorators), and deterministic fakes.
//!
//! - Immutable value objects: [`RawInputEvent`], [`PointerBounds`], [`InputFault`].
//! - Polymorphic contracts: [`RawEventSource`], [`InputSource`], [`InputAuditSink`].
//! - Hardware driver: [`VirtioInput`] + [`VirtioInputMemory`].
//! - Composable decorators: [`NoRepeatRawSource`], [`EvdevInputSource`], [`CountedInputSource`],
//!   [`AuditedInputSource`], and [`RingInputLog`].
//! - Test fakes: [`FakeRawEventSource`], [`FakeInputSource`].

#![no_std]
#![forbid(unsafe_code)]

use core::fmt;
use core::sync::atomic::{fence, Ordering};

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};
use badger_compositor::{InputEvent, KeyCap, KeyCode, KeyStroke, Modifiers};
use badger_dma::{CacheCoherency, DmaAddress, DmaDirection};
use badger_virtio::{
    AddressMap, DescEntry, MmioRegisterBus, SplitVirtqueue, VirtioDeviceKind, VirtioFault,
    VirtioMmioTransport,
};

/// Linux evdev event types (`<linux/input-event-codes.h>`).
pub mod evdev {
    /// Synchronization event (`EV_SYN`).
    pub const EV_SYN: u16 = 0x00;
    /// Key / button state change (`EV_KEY`).
    pub const EV_KEY: u16 = 0x01;
    /// Absolute pointer axis (`EV_ABS`).
    pub const EV_ABS: u16 = 0x03;

    /// Key release value (`0`).
    pub const KEY_RELEASE: u32 = 0;
    /// Key press value (`1`).
    pub const KEY_PRESS: u32 = 1;
    /// Key auto-repeat value (`2`).
    pub const KEY_REPEAT: u32 = 2;

    /// `KEY_ESC`.
    pub const KEY_ESC: u16 = 1;
    /// `KEY_1`..`KEY_0`.
    pub const KEY_1: u16 = 2;
    pub const KEY_2: u16 = 3;
    pub const KEY_3: u16 = 4;
    pub const KEY_4: u16 = 5;
    pub const KEY_5: u16 = 6;
    pub const KEY_6: u16 = 7;
    pub const KEY_7: u16 = 8;
    pub const KEY_8: u16 = 9;
    pub const KEY_9: u16 = 10;
    pub const KEY_0: u16 = 11;
    pub const KEY_MINUS: u16 = 12;
    pub const KEY_EQUAL: u16 = 13;
    /// `KEY_BACKSPACE`.
    pub const KEY_BACKSPACE: u16 = 14;
    /// `KEY_TAB`.
    pub const KEY_TAB: u16 = 15;
    /// Top QWERTY row.
    pub const KEY_Q: u16 = 16;
    pub const KEY_W: u16 = 17;
    pub const KEY_E: u16 = 18;
    pub const KEY_R: u16 = 19;
    pub const KEY_T: u16 = 20;
    pub const KEY_Y: u16 = 21;
    pub const KEY_U: u16 = 22;
    pub const KEY_I: u16 = 23;
    pub const KEY_O: u16 = 24;
    pub const KEY_P: u16 = 25;
    pub const KEY_LEFTBRACE: u16 = 26;
    pub const KEY_RIGHTBRACE: u16 = 27;
    /// `KEY_ENTER`.
    pub const KEY_ENTER: u16 = 28;
    /// `KEY_KPENTER` (numeric keypad Enter).
    pub const KEY_KPENTER: u16 = 96;
    /// Left Control.
    pub const KEY_LEFTCTRL: u16 = 29;
    /// Home QWERTY row.
    pub const KEY_A: u16 = 30;
    pub const KEY_S: u16 = 31;
    pub const KEY_D: u16 = 32;
    pub const KEY_F: u16 = 33;
    pub const KEY_G: u16 = 34;
    pub const KEY_H: u16 = 35;
    pub const KEY_J: u16 = 36;
    pub const KEY_K: u16 = 37;
    pub const KEY_L: u16 = 38;
    pub const KEY_SEMICOLON: u16 = 39;
    pub const KEY_APOSTROPHE: u16 = 40;
    /// Grave / circumflex key (`KEY_GRAVE`).
    pub const KEY_GRAVE: u16 = 41;
    /// Left Shift.
    pub const KEY_LEFTSHIFT: u16 = 42;
    /// Backslash / ISO hash key (`KEY_BACKSLASH`).
    pub const KEY_BACKSLASH: u16 = 43;
    /// Bottom QWERTY row.
    pub const KEY_Z: u16 = 44;
    pub const KEY_X: u16 = 45;
    pub const KEY_C: u16 = 46;
    pub const KEY_V: u16 = 47;
    pub const KEY_B: u16 = 48;
    pub const KEY_N: u16 = 49;
    pub const KEY_M: u16 = 50;
    pub const KEY_COMMA: u16 = 51;
    pub const KEY_DOT: u16 = 52;
    pub const KEY_SLASH: u16 = 53;
    /// Right Shift.
    pub const KEY_RIGHTSHIFT: u16 = 54;
    /// Numeric keypad `*`.
    pub const KEY_KPASTERISK: u16 = 55;
    /// Left Alt.
    pub const KEY_LEFTALT: u16 = 56;
    /// `KEY_SPACE`.
    pub const KEY_SPACE: u16 = 57;
    /// `KEY_CAPSLOCK` — uppercase letter lock.
    pub const KEY_CAPSLOCK: u16 = 58;
    /// Numeric keypad digits and operators.
    pub const KEY_KP7: u16 = 71;
    pub const KEY_KP8: u16 = 72;
    pub const KEY_KP9: u16 = 73;
    pub const KEY_KPMINUS: u16 = 74;
    pub const KEY_KP4: u16 = 75;
    pub const KEY_KP5: u16 = 76;
    pub const KEY_KP6: u16 = 77;
    pub const KEY_KPPLUS: u16 = 78;
    pub const KEY_KP1: u16 = 79;
    pub const KEY_KP2: u16 = 80;
    pub const KEY_KP3: u16 = 81;
    pub const KEY_KP0: u16 = 82;
    pub const KEY_KPDOT: u16 = 83;
    /// ISO 102nd key next to Left Shift (`<` / `>` / `|` on DE-QWERTZ).
    pub const KEY_102ND: u16 = 86;
    /// Right Control.
    pub const KEY_RIGHTCTRL: u16 = 97;
    /// Numeric keypad `/`.
    pub const KEY_KPSLASH: u16 = 98;
    /// Right Alt / `AltGr`.
    pub const KEY_RIGHTALT: u16 = 100;
    /// Navigation & forward-delete cluster.
    pub const KEY_HOME: u16 = 102;
    pub const KEY_UP: u16 = 103;
    pub const KEY_PAGEUP: u16 = 104;
    pub const KEY_LEFT: u16 = 105;
    pub const KEY_RIGHT: u16 = 106;
    pub const KEY_END: u16 = 107;
    pub const KEY_DOWN: u16 = 108;
    pub const KEY_PAGEDOWN: u16 = 109;
    pub const KEY_DELETE: u16 = 111;

    /// Absolute X axis (`ABS_X`, `0..=32767` on QEMU `virtio-tablet-device`).
    pub const ABS_X: u16 = 0x00;
    /// Absolute Y axis (`ABS_Y`, `0..=32767` on QEMU `virtio-tablet-device`).
    pub const ABS_Y: u16 = 0x01;
    /// Primary pointer button (`BTN_LEFT`).
    pub const BTN_LEFT: u16 = 0x110;
    /// Maximum coordinate value reported by QEMU `virtio-tablet-device`.
    pub const VIRTIO_ABS_MAX: u32 = 32_767;
}

const EVENT_QUEUE_INDEX: u16 = 0;
const EVENT_QUEUE_SIZE: usize = 64;
const RAW_EVENT_BYTES: usize = 8;

/// Immutable 8-byte VirtIO 1.2 Input event (`struct virtio_input_event`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RawInputEvent {
    ev_type: u16,
    code: u16,
    value: u32,
}

impl RawInputEvent {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(ev_type: u16, code: u16, value: u32) -> Self {
        Self {
            ev_type,
            code,
            value,
        }
    }

    /// Secondary constructor decoding an 8-byte little-endian VirtIO wire record.
    #[must_use]
    pub const fn from_le_bytes(bytes: [u8; RAW_EVENT_BYTES]) -> Self {
        Self::new(
            u16::from_le_bytes([bytes[0], bytes[1]]),
            u16::from_le_bytes([bytes[2], bytes[3]]),
            u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        )
    }

    /// Secondary constructor for a key press (`EV_KEY`, `value = 1`).
    #[must_use]
    pub const fn key_press(code: u16) -> Self {
        Self::new(evdev::EV_KEY, code, evdev::KEY_PRESS)
    }

    /// Secondary constructor for a key release (`EV_KEY`, `value = 0`).
    #[must_use]
    pub const fn key_release(code: u16) -> Self {
        Self::new(evdev::EV_KEY, code, evdev::KEY_RELEASE)
    }

    /// Secondary constructor for a key auto-repeat (`EV_KEY`, `value = 2`).
    #[must_use]
    pub const fn key_repeat(code: u16) -> Self {
        Self::new(evdev::EV_KEY, code, evdev::KEY_REPEAT)
    }

    /// Linux evdev event type (`EV_KEY`, `EV_ABS`, `EV_SYN`, ...).
    #[must_use]
    pub const fn ev_type(self) -> u16 {
        self.ev_type
    }

    /// Linux evdev key/axis code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }

    /// Event payload value (`0` = release, `1` = press, `2` = repeat, or axis coordinate).
    #[must_use]
    pub const fn value(self) -> u32 {
        self.value
    }
}

/// Immutable display coordinate bounds used to scale `EV_ABS` tablet axes into pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PointerBounds {
    width: u32,
    height: u32,
}

impl PointerBounds {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Scales a raw `0..=32767` `ABS_X` coordinate into `0..width`.
    #[must_use]
    pub const fn scale_x(self, raw: u32) -> u32 {
        if self.width == 0 {
            return 0;
        }
        let clamped = if raw > evdev::VIRTIO_ABS_MAX {
            evdev::VIRTIO_ABS_MAX
        } else {
            raw
        };
        let scaled =
            ((clamped as u64) * (self.width as u64)) / ((evdev::VIRTIO_ABS_MAX as u64) + 1);
        scaled as u32
    }

    /// Scales a raw `0..=32767` `ABS_Y` coordinate into `0..height`.
    #[must_use]
    pub const fn scale_y(self, raw: u32) -> u32 {
        if self.height == 0 {
            return 0;
        }
        let clamped = if raw > evdev::VIRTIO_ABS_MAX {
            evdev::VIRTIO_ABS_MAX
        } else {
            raw
        };
        let scaled =
            ((clamped as u64) * (self.height as u64)) / ((evdev::VIRTIO_ABS_MAX as u64) + 1);
        scaled as u32
    }
}

/// Typed failure raised by [`RawEventSource`] or [`InputSource`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFault {
    /// Underlying VirtIO MMIO transport, queue, or DMA cache error.
    Transport(VirtioFault),
    /// Completed descriptor index exceeded the pre-allocated event slot ring.
    InvalidSlotIndex(u16),
}

impl fmt::Display for InputFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(err) => write!(f, "virtio-input transport fault: {err}"),
            Self::InvalidSlotIndex(idx) => {
                write!(
                    f,
                    "virtio-input completed descriptor index {idx} out of range"
                )
            }
        }
    }
}

/// Minimal 1-method contract polling raw 8-byte VirtIO/evdev input events.
pub trait RawEventSource {
    /// Returns the next pending [`RawInputEvent`], or `Ok(None)` if the queue is currently empty.
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault>;
}

impl<R: RawEventSource + ?Sized> RawEventSource for &mut R {
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault> {
        (**self).poll_raw()
    }
}

/// Minimal 1-method hardware-blind contract polling semantic [`InputEvent`]s.
pub trait InputSource {
    /// Returns the next semantic [`InputEvent`], or `Ok(None)` if no semantic event is ready.
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault>;
}

impl<S: InputSource + ?Sized> InputSource for &mut S {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        (**self).poll_event()
    }
}

/// Minimal 1-method contract updating pointer coordinate scaling bounds through composable
/// [`InputSource`] decorators after a live display resize.
pub trait ResizableInput {
    /// Updates the display coordinate bounds used to scale absolute pointer events.
    fn resize(&mut self, bounds: PointerBounds);
}

impl<S: ResizableInput + ?Sized> ResizableInput for &mut S {
    fn resize(&mut self, bounds: PointerBounds) {
        (**self).resize(bounds);
    }
}

/// Minimal 1-method contract switching keyboard layout language through composable
/// [`InputSource`] decorators after a live OS language change.
pub trait LocalizedInput {
    /// Selects the default keyboard layout for `language`.
    fn set_language(&mut self, language: LanguageTag);
}

impl<S: LocalizedInput + ?Sized> LocalizedInput for &mut S {
    fn set_language(&mut self, language: LanguageTag) {
        (**self).set_language(language);
    }
}

/// Minimal 1-method contract switching the active physical [`KeyboardLayout`] independently of
/// the UI language (e.g. English UI with a German DE-QWERTZ keyboard).
pub trait LayoutInput {
    /// Selects `layout` as the active keyboard layout.
    fn set_layout(&mut self, layout: KeyboardLayout);
}

impl<S: LayoutInput + ?Sized> LayoutInput for &mut S {
    fn set_layout(&mut self, layout: KeyboardLayout) {
        (**self).set_layout(layout);
    }
}

/// Polymorphic audit sink receiving semantic [`InputEvent`]s from [`AuditedInputSource`].
pub trait InputAuditSink {
    /// Records a single semantic input event.
    fn record(&mut self, event: InputEvent);
}

/// Fixed-capacity zero-heap ring buffer implementing [`InputAuditSink`].
pub struct RingInputLog<const N: usize> {
    entries: [Option<InputEvent>; N],
    cursor: usize,
    total: u64,
}

impl<const N: usize> RingInputLog<N> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            cursor: 0,
            total: 0,
        }
    }

    /// Total number of semantic events ever recorded.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// Most recently recorded semantic event, if any.
    #[must_use]
    pub fn latest(&self) -> Option<InputEvent> {
        if N == 0 || self.total == 0 {
            return None;
        }
        let idx = if self.cursor == 0 {
            N - 1
        } else {
            self.cursor - 1
        };
        self.entries[idx]
    }
}

impl<const N: usize> Default for RingInputLog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> InputAuditSink for RingInputLog<N> {
    fn record(&mut self, event: InputEvent) {
        self.total = self.total.saturating_add(1);
        if N > 0 {
            self.entries[self.cursor] = Some(event);
            self.cursor = (self.cursor + 1) % N;
        }
    }
}

/// Cache-line aligned 8-byte VirtIO input event DMA slot preventing false sharing.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct AlignedEventSlot {
    bytes: [u8; RAW_EVENT_BYTES],
}

impl AlignedEventSlot {
    const ZERO: Self = Self {
        bytes: [0; RAW_EVENT_BYTES],
    };
}

/// Page-aligned DMA arena holding the `eventq` Split Virtqueue and 16 pre-posted event slots.
#[repr(C, align(4096))]
pub struct VirtioInputMemory {
    eventq: SplitVirtqueue<EVENT_QUEUE_SIZE>,
    slots: [AlignedEventSlot; EVENT_QUEUE_SIZE],
}

impl VirtioInputMemory {
    /// Code-free primary constructor for static `.bss` placement.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            eventq: SplitVirtqueue::new(),
            slots: [AlignedEventSlot::ZERO; EVENT_QUEUE_SIZE],
        }
    }
}

impl Default for VirtioInputMemory {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Input driver (`eventq`, queue 0) implementing
/// [`RawEventSource`].
pub struct VirtioInput<'m, B, C, T> {
    transport: VirtioMmioTransport<B>,
    memory: &'m mut VirtioInputMemory,
    cache: C,
    translator: T,
    slot_for_desc: [u8; EVENT_QUEUE_SIZE],
}

impl<'m, B, C, T> VirtioInput<'m, B, C, T> {
    /// Primary code-free constructor.
    #[must_use]
    const fn from_parts(
        transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioInputMemory,
        cache: C,
        translator: T,
        slot_for_desc: [u8; EVENT_QUEUE_SIZE],
    ) -> Self {
        Self {
            transport,
            memory,
            cache,
            translator,
            slot_for_desc,
        }
    }

    /// Releases the underlying [`VirtioMmioTransport`].
    #[must_use]
    pub fn into_transport(self) -> VirtioMmioTransport<B> {
        self.transport
    }
}

impl<'m, B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> VirtioInput<'m, B, C, T> {
    /// Probes, negotiates, configures `eventq` (queue 0), pre-posts all 16 device-writable
    /// event slots, and transitions the device to `DRIVER_OK`.
    pub fn initialize(
        mut transport: VirtioMmioTransport<B>,
        memory: &'m mut VirtioInputMemory,
        cache: C,
        translator: T,
    ) -> Result<Self, InputFault> {
        transport
            .negotiate_features(VirtioDeviceKind::Input, 0)
            .map_err(InputFault::Transport)?;

        let queue_addrs = memory
            .eventq
            .queue_addresses(|virt| translator.virt_to_phys(virt));
        transport
            .configure_queue(EVENT_QUEUE_INDEX, memory.eventq.capacity(), queue_addrs)
            .map_err(InputFault::Transport)?;

        let mut driver =
            Self::from_parts(transport, memory, cache, translator, [0; EVENT_QUEUE_SIZE]);
        for slot_idx in 0..EVENT_QUEUE_SIZE {
            driver.post_slot(slot_idx)?;
        }
        driver.transport.finish_init();
        fence(Ordering::SeqCst);
        driver.transport.notify_queue(EVENT_QUEUE_INDEX);
        Ok(driver)
    }

    fn post_slot(&mut self, slot_idx: usize) -> Result<(), InputFault> {
        let phys = self
            .translator
            .virt_to_phys(self.memory.slots[slot_idx].bytes.as_ptr());
        self.cache
            .prepare(
                DmaAddress::new(phys),
                RAW_EVENT_BYTES,
                DmaDirection::FromDevice,
            )
            .map_err(|err| InputFault::Transport(VirtioFault::Cache(err)))?;
        let entry = [DescEntry::device_write(phys, RAW_EVENT_BYTES as u32)];
        let head = self
            .memory
            .eventq
            .push_chain(&entry)
            .map_err(|err| InputFault::Transport(VirtioFault::Queue(err)))?;
        if (head as usize) >= EVENT_QUEUE_SIZE {
            return Err(InputFault::InvalidSlotIndex(head));
        }
        self.slot_for_desc[head as usize] = slot_idx as u8;
        Ok(())
    }
}

impl<B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> RawEventSource
    for VirtioInput<'_, B, C, T>
{
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault> {
        let Some(completion) = self.memory.eventq.pop_used() else {
            return Ok(None);
        };
        let _ = self.transport.acknowledge_interrupt();
        let desc_head = completion.head() as usize;
        if desc_head >= EVENT_QUEUE_SIZE {
            return Err(InputFault::InvalidSlotIndex(completion.head()));
        }
        let slot_idx = self.slot_for_desc[desc_head] as usize;
        let phys = self
            .translator
            .virt_to_phys(self.memory.slots[slot_idx].bytes.as_ptr());
        self.cache
            .finish(
                DmaAddress::new(phys),
                RAW_EVENT_BYTES,
                DmaDirection::FromDevice,
            )
            .map_err(|err| InputFault::Transport(VirtioFault::Cache(err)))?;

        let raw = RawInputEvent::from_le_bytes(self.memory.slots[slot_idx].bytes);
        self.post_slot(slot_idx)?;
        fence(Ordering::SeqCst);
        self.transport.notify_queue(EVENT_QUEUE_INDEX);
        Ok(Some(raw))
    }
}

/// [`RawEventSource`] decorator filtering out `EV_KEY` auto-repeat events (`value == 2`)
/// so navigation toggles and commands fire once per physical key press.
pub struct NoRepeatRawSource<R> {
    origin: R,
}

impl<R> NoRepeatRawSource<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }

    /// Releases the inner raw event source.
    #[must_use]
    pub fn into_inner(self) -> R {
        self.origin
    }
}

impl<R: RawEventSource> RawEventSource for NoRepeatRawSource<R> {
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault> {
        loop {
            let Some(raw) = self.origin.poll_raw()? else {
                return Ok(None);
            };
            if raw.ev_type() == evdev::EV_KEY && raw.value() == evdev::KEY_REPEAT {
                continue;
            }
            return Ok(Some(raw));
        }
    }
}

/// [`RawEventSource`] decorator filtering out OS auto-repeat (`KEY_REPEAT`) **only** for
/// one-shot toggle keys (`CapsLock`, `Escape`), modifier keys, and `Alt+...` desktop shortcuts,
/// while preserving smooth key repeat for editing and navigation (`Backspace`, arrows, `WASD`).
pub struct NoToggleRepeatRawSource<R> {
    origin: R,
    alt_left: bool,
    alt_right: bool,
}

impl<R> NoToggleRepeatRawSource<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self {
            origin,
            alt_left: false,
            alt_right: false,
        }
    }

    /// Releases the inner raw event source.
    #[must_use]
    pub fn into_inner(self) -> R {
        self.origin
    }

    const fn is_non_repeatable(&self, code: u16) -> bool {
        self.alt_left
            || self.alt_right
            || matches!(
                code,
                evdev::KEY_CAPSLOCK
                    | evdev::KEY_ESC
                    | evdev::KEY_LEFTSHIFT
                    | evdev::KEY_RIGHTSHIFT
                    | evdev::KEY_LEFTCTRL
                    | evdev::KEY_RIGHTCTRL
                    | evdev::KEY_LEFTALT
                    | evdev::KEY_RIGHTALT
            )
    }
}

impl<R: RawEventSource> RawEventSource for NoToggleRepeatRawSource<R> {
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault> {
        loop {
            let Some(raw) = self.origin.poll_raw()? else {
                return Ok(None);
            };
            if raw.ev_type() == evdev::EV_KEY {
                match raw.code() {
                    evdev::KEY_LEFTALT => self.alt_left = raw.value() != evdev::KEY_RELEASE,
                    evdev::KEY_RIGHTALT => self.alt_right = raw.value() != evdev::KEY_RELEASE,
                    _ => {}
                }
                if raw.value() == evdev::KEY_REPEAT && self.is_non_repeatable(raw.code()) {
                    continue;
                }
            }
            return Ok(Some(raw));
        }
    }
}

/// Polymorphic keymap contract translating Linux evdev keycodes into layout-aware [`KeyCap`]s
/// and optional third-level `AltGr` characters (zero boolean flag arguments).
pub trait Keymap {
    /// Returns the [`KeyCap`] (`base`, `shifted`) printed on `code`, or `None` for non-printable keys.
    fn keycap(&self, code: u16) -> Option<KeyCap>;

    /// Decodes the third-level `AltGr` character for `code`, if defined by this layout.
    fn decode_alt_gr(&self, _code: u16) -> Option<char> {
        None
    }
}

/// Composable [`Keymap`] decorator adding standard numeric keypad keys (`0`–`9`, `+`, `-`, `*`,
/// `/`, `.`) atop any base [`Keymap`] without duplicating numpad tables per layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumpadKeymap<K> {
    origin: K,
}

impl<K> NumpadKeymap<K> {
    /// Code-free primary constructor decorating `origin` with numeric keypad support.
    #[must_use]
    pub const fn new(origin: K) -> Self {
        Self { origin }
    }
}

impl<K: Keymap> Keymap for NumpadKeymap<K> {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        let kp = match code {
            evdev::KEY_KP0 => '0',
            evdev::KEY_KP1 => '1',
            evdev::KEY_KP2 => '2',
            evdev::KEY_KP3 => '3',
            evdev::KEY_KP4 => '4',
            evdev::KEY_KP5 => '5',
            evdev::KEY_KP6 => '6',
            evdev::KEY_KP7 => '7',
            evdev::KEY_KP8 => '8',
            evdev::KEY_KP9 => '9',
            evdev::KEY_KPPLUS => '+',
            evdev::KEY_KPMINUS => '-',
            evdev::KEY_KPASTERISK => '*',
            evdev::KEY_KPSLASH => '/',
            evdev::KEY_KPDOT => '.',
            _ => return self.origin.keycap(code),
        };
        Some(KeyCap::uniform(kp))
    }

    fn decode_alt_gr(&self, code: u16) -> Option<char> {
        self.origin.decode_alt_gr(code)
    }
}

/// Base 2-layer US-QWERTY [`Keymap`] decorated by [`NumpadKeymap`] inside [`UsQwertyKeymap`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct UsQwertyBase;

impl UsQwertyBase {
    const fn new() -> Self {
        Self
    }
}

impl Keymap for UsQwertyBase {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        let (base, shifted) = match code {
            evdev::KEY_1 => ('1', '!'),
            evdev::KEY_2 => ('2', '@'),
            evdev::KEY_3 => ('3', '#'),
            evdev::KEY_4 => ('4', '$'),
            evdev::KEY_5 => ('5', '%'),
            evdev::KEY_6 => ('6', '^'),
            evdev::KEY_7 => ('7', '&'),
            evdev::KEY_8 => ('8', '*'),
            evdev::KEY_9 => ('9', '('),
            evdev::KEY_0 => ('0', ')'),
            evdev::KEY_MINUS => ('-', '_'),
            evdev::KEY_EQUAL => ('=', '+'),
            evdev::KEY_Q => ('q', 'Q'),
            evdev::KEY_W => ('w', 'W'),
            evdev::KEY_E => ('e', 'E'),
            evdev::KEY_R => ('r', 'R'),
            evdev::KEY_T => ('t', 'T'),
            evdev::KEY_Y => ('y', 'Y'),
            evdev::KEY_U => ('u', 'U'),
            evdev::KEY_I => ('i', 'I'),
            evdev::KEY_O => ('o', 'O'),
            evdev::KEY_P => ('p', 'P'),
            evdev::KEY_LEFTBRACE => ('[', '{'),
            evdev::KEY_RIGHTBRACE => (']', '}'),
            evdev::KEY_A => ('a', 'A'),
            evdev::KEY_S => ('s', 'S'),
            evdev::KEY_D => ('d', 'D'),
            evdev::KEY_F => ('f', 'F'),
            evdev::KEY_G => ('g', 'G'),
            evdev::KEY_H => ('h', 'H'),
            evdev::KEY_J => ('j', 'J'),
            evdev::KEY_K => ('k', 'K'),
            evdev::KEY_L => ('l', 'L'),
            evdev::KEY_SEMICOLON => (';', ':'),
            evdev::KEY_APOSTROPHE => ('\'', '"'),
            evdev::KEY_GRAVE => ('`', '~'),
            evdev::KEY_BACKSLASH => ('\\', '|'),
            evdev::KEY_Z => ('z', 'Z'),
            evdev::KEY_X => ('x', 'X'),
            evdev::KEY_C => ('c', 'C'),
            evdev::KEY_V => ('v', 'V'),
            evdev::KEY_B => ('b', 'B'),
            evdev::KEY_N => ('n', 'N'),
            evdev::KEY_M => ('m', 'M'),
            evdev::KEY_COMMA => (',', '<'),
            evdev::KEY_DOT => ('.', '>'),
            evdev::KEY_SLASH => ('/', '?'),
            evdev::KEY_SPACE => (' ', ' '),
            _ => return None,
        };
        Some(KeyCap::new(base, shifted))
    }
}

/// Standard US-QWERTY [`Keymap`] facade composing [`NumpadKeymap`] over [`UsQwertyBase`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsQwertyKeymap {
    inner: NumpadKeymap<UsQwertyBase>,
}

impl UsQwertyKeymap {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: NumpadKeymap::new(UsQwertyBase::new()),
        }
    }
}

impl Default for UsQwertyKeymap {
    fn default() -> Self {
        Self::new()
    }
}

impl Keymap for UsQwertyKeymap {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        self.inner.keycap(code)
    }

    fn decode_alt_gr(&self, code: u16) -> Option<char> {
        self.inner.decode_alt_gr(code)
    }
}

/// Composable [`Keymap`] decorator adding a third-level `AltGr` (`RightAlt`) character table
/// atop any base 2-layer [`Keymap`] (reusable across DE-QWERTZ, FR-AZERTY, ES, IT, etc.).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AltGrKeymap<K> {
    origin: K,
    table: &'static [(u16, char)],
}

impl<K> AltGrKeymap<K> {
    /// Code-free primary constructor decorating `origin` with a static `(evdev_code, char)` table.
    #[must_use]
    pub const fn new(origin: K, table: &'static [(u16, char)]) -> Self {
        Self { origin, table }
    }
}

impl<K: Keymap> Keymap for AltGrKeymap<K> {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        self.origin.keycap(code)
    }

    fn decode_alt_gr(&self, code: u16) -> Option<char> {
        self.table
            .iter()
            .find_map(|&(k, ch)| (k == code).then_some(ch))
            .or_else(|| self.origin.decode_alt_gr(code))
    }
}

const DE_ALTGR_TABLE: &[(u16, char)] = &[
    (evdev::KEY_Q, '@'),
    (evdev::KEY_E, '€'),
    (evdev::KEY_M, 'µ'),
    (evdev::KEY_2, '²'),
    (evdev::KEY_3, '³'),
    (evdev::KEY_7, '{'),
    (evdev::KEY_8, '['),
    (evdev::KEY_9, ']'),
    (evdev::KEY_0, '}'),
    (evdev::KEY_MINUS, '\\'),
    (evdev::KEY_RIGHTBRACE, '~'),
    (evdev::KEY_102ND, '|'),
];

/// Base 2-layer DIN 2137 DE-QWERTZ keymap (Base + Shift) decorated by [`AltGrKeymap`] and
/// [`NumpadKeymap`] inside [`DeQwertzKeymap`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DeQwertzBase;

impl DeQwertzBase {
    const fn new() -> Self {
        Self
    }
}

impl Keymap for DeQwertzBase {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        let (base, shifted) = match code {
            evdev::KEY_GRAVE => ('^', '°'),
            evdev::KEY_1 => ('1', '!'),
            evdev::KEY_2 => ('2', '"'),
            evdev::KEY_3 => ('3', '§'),
            evdev::KEY_4 => ('4', '$'),
            evdev::KEY_5 => ('5', '%'),
            evdev::KEY_6 => ('6', '&'),
            evdev::KEY_7 => ('7', '/'),
            evdev::KEY_8 => ('8', '('),
            evdev::KEY_9 => ('9', ')'),
            evdev::KEY_0 => ('0', '='),
            evdev::KEY_MINUS => ('ß', '?'),
            evdev::KEY_EQUAL => ('´', '`'),
            evdev::KEY_Q => ('q', 'Q'),
            evdev::KEY_W => ('w', 'W'),
            evdev::KEY_E => ('e', 'E'),
            evdev::KEY_R => ('r', 'R'),
            evdev::KEY_T => ('t', 'T'),
            evdev::KEY_Y => ('z', 'Z'),
            evdev::KEY_U => ('u', 'U'),
            evdev::KEY_I => ('i', 'I'),
            evdev::KEY_O => ('o', 'O'),
            evdev::KEY_P => ('p', 'P'),
            evdev::KEY_LEFTBRACE => ('ü', 'Ü'),
            evdev::KEY_RIGHTBRACE => ('+', '*'),
            evdev::KEY_A => ('a', 'A'),
            evdev::KEY_S => ('s', 'S'),
            evdev::KEY_D => ('d', 'D'),
            evdev::KEY_F => ('f', 'F'),
            evdev::KEY_G => ('g', 'G'),
            evdev::KEY_H => ('h', 'H'),
            evdev::KEY_J => ('j', 'J'),
            evdev::KEY_K => ('k', 'K'),
            evdev::KEY_L => ('l', 'L'),
            evdev::KEY_SEMICOLON => ('ö', 'Ö'),
            evdev::KEY_APOSTROPHE => ('ä', 'Ä'),
            evdev::KEY_BACKSLASH => ('#', '\''),
            evdev::KEY_102ND => ('<', '>'),
            evdev::KEY_Z => ('y', 'Y'),
            evdev::KEY_X => ('x', 'X'),
            evdev::KEY_C => ('c', 'C'),
            evdev::KEY_V => ('v', 'V'),
            evdev::KEY_B => ('b', 'B'),
            evdev::KEY_N => ('n', 'N'),
            evdev::KEY_M => ('m', 'M'),
            evdev::KEY_COMMA => (',', ';'),
            evdev::KEY_DOT => ('.', ':'),
            evdev::KEY_SLASH => ('-', '_'),
            evdev::KEY_SPACE => (' ', ' '),
            _ => return None,
        };
        Some(KeyCap::new(base, shifted))
    }
}

/// German DIN 2137 DE-QWERTZ [`Keymap`] facade composing [`NumpadKeymap`] over [`AltGrKeymap`]
/// over [`DeQwertzBase`] (`y`/`z` swapped, `ä ö ü ß`, German Shift punctuation, numpad, and
/// `AltGr` `@ € { [ ] } \ ~ | ² ³ µ`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeQwertzKeymap {
    inner: NumpadKeymap<AltGrKeymap<DeQwertzBase>>,
}

impl DeQwertzKeymap {
    /// Code-free primary constructor assembling the DE-QWERTZ + `AltGr` + Numpad decorator stack.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: NumpadKeymap::new(AltGrKeymap::new(DeQwertzBase::new(), DE_ALTGR_TABLE)),
        }
    }
}

impl Default for DeQwertzKeymap {
    fn default() -> Self {
        Self::new()
    }
}

impl Keymap for DeQwertzKeymap {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        self.inner.keycap(code)
    }

    fn decode_alt_gr(&self, code: u16) -> Option<char> {
        self.inner.decode_alt_gr(code)
    }
}

/// Immutable physical keyboard layout identifier decoupled from UI display language so users can
/// freely combine e.g. English UI with a German DE-QWERTZ keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardLayout {
    /// Standard ANSI US-QWERTY layout.
    #[default]
    UsQwerty,
    /// German DIN 2137 DE-QWERTZ layout.
    DeQwertz,
}

impl KeyboardLayout {
    /// Default physical [`KeyboardLayout`] derived from a BCP-47 [`LanguageTag`].
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, Self::DeQwertz),
            Self::UsQwerty,
        )
        .resolve(language)
    }

    /// Cycles to the next supported physical keyboard layout.
    #[must_use]
    pub const fn cycle(self) -> Self {
        match self {
            Self::UsQwerty => Self::DeQwertz,
            Self::DeQwertz => Self::UsQwerty,
        }
    }

    /// Short canonical UI label (`"US-QWERTY"` / `"DE-QWERTZ"`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::UsQwerty => "US-QWERTY",
            Self::DeQwertz => "DE-QWERTZ",
        }
    }
}

/// Single OS keymap boundary resolving a [`KeyboardLayout`] (or BCP-47 [`LanguageTag`]) into
/// [`UsQwertyKeymap`] or [`DeQwertzKeymap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalizedKeymap {
    UsQwerty(UsQwertyKeymap),
    DeQwertz(DeQwertzKeymap),
}

impl LocalizedKeymap {
    /// Deterministic English US-QWERTY default layout.
    #[must_use]
    pub const fn us_qwerty() -> Self {
        Self::UsQwerty(UsQwertyKeymap::new())
    }

    /// German DE-QWERTZ layout.
    #[must_use]
    pub const fn de_qwertz() -> Self {
        Self::DeQwertz(DeQwertzKeymap::new())
    }

    /// Selects the concrete [`Keymap`] for an explicit [`KeyboardLayout`].
    #[must_use]
    pub const fn for_layout(layout: KeyboardLayout) -> Self {
        match layout {
            KeyboardLayout::UsQwerty => Self::us_qwerty(),
            KeyboardLayout::DeQwertz => Self::de_qwertz(),
        }
    }

    /// Resolves `language` through the open [`DefaultLocalized`] decorator chain (`exact → base → EN`).
    #[must_use]
    pub fn for_language(language: LanguageTag) -> Self {
        Self::for_layout(KeyboardLayout::for_language(language))
    }

    /// Active [`KeyboardLayout`] represented by this keymap.
    #[must_use]
    pub const fn layout(self) -> KeyboardLayout {
        match self {
            Self::UsQwerty(_) => KeyboardLayout::UsQwerty,
            Self::DeQwertz(_) => KeyboardLayout::DeQwertz,
        }
    }

    /// Active canonical [`LanguageTag`] corresponding to this layout.
    #[must_use]
    pub const fn language(self) -> LanguageTag {
        match self {
            Self::UsQwerty(_) => LanguageTag::EN,
            Self::DeQwertz(_) => LanguageTag::DE,
        }
    }
}

impl Default for LocalizedKeymap {
    fn default() -> Self {
        Self::us_qwerty()
    }
}

impl Keymap for LocalizedKeymap {
    fn keycap(&self, code: u16) -> Option<KeyCap> {
        match self {
            Self::UsQwerty(map) => map.keycap(code),
            Self::DeQwertz(map) => map.keycap(code),
        }
    }

    fn decode_alt_gr(&self, code: u16) -> Option<char> {
        match self {
            Self::UsQwerty(map) => map.decode_alt_gr(code),
            Self::DeQwertz(map) => map.decode_alt_gr(code),
        }
    }
}

/// Immutable Left/Right Shift modifier state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DualModifier {
    left: bool,
    right: bool,
}

impl DualModifier {
    const fn new() -> Self {
        Self {
            left: false,
            right: false,
        }
    }

    const fn with_left(self, pressed: bool) -> Self {
        Self {
            left: pressed,
            right: self.right,
        }
    }

    const fn with_right(self, pressed: bool) -> Self {
        Self {
            left: self.left,
            right: pressed,
        }
    }

    const fn is_active(self) -> bool {
        self.left || self.right
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ModifierKeys {
    shift: DualModifier,
    ctrl: DualModifier,
    alt: DualModifier,
    caps_lock: bool,
}

impl ModifierKeys {
    const fn from_parts(
        shift: DualModifier,
        ctrl: DualModifier,
        alt: DualModifier,
        caps_lock: bool,
    ) -> Self {
        Self {
            shift,
            ctrl,
            alt,
            caps_lock,
        }
    }

    const fn new() -> Self {
        Self::from_parts(
            DualModifier::new(),
            DualModifier::new(),
            DualModifier::new(),
            false,
        )
    }

    const fn absorbed(self, code: u16, value: u32) -> Option<Self> {
        let pressed = value != evdev::KEY_RELEASE;
        match code {
            evdev::KEY_LEFTSHIFT => Some(Self::from_parts(
                self.shift.with_left(pressed),
                self.ctrl,
                self.alt,
                self.caps_lock,
            )),
            evdev::KEY_RIGHTSHIFT => Some(Self::from_parts(
                self.shift.with_right(pressed),
                self.ctrl,
                self.alt,
                self.caps_lock,
            )),
            evdev::KEY_LEFTCTRL => Some(Self::from_parts(
                self.shift,
                self.ctrl.with_left(pressed),
                self.alt,
                self.caps_lock,
            )),
            evdev::KEY_RIGHTCTRL => Some(Self::from_parts(
                self.shift,
                self.ctrl.with_right(pressed),
                self.alt,
                self.caps_lock,
            )),
            evdev::KEY_LEFTALT => Some(Self::from_parts(
                self.shift,
                self.ctrl,
                self.alt.with_left(pressed),
                self.caps_lock,
            )),
            evdev::KEY_RIGHTALT => Some(Self::from_parts(
                self.shift,
                self.ctrl,
                self.alt.with_right(pressed),
                self.caps_lock,
            )),
            evdev::KEY_CAPSLOCK => {
                let next_caps = if value == evdev::KEY_PRESS {
                    !self.caps_lock
                } else {
                    self.caps_lock
                };
                Some(Self::from_parts(self.shift, self.ctrl, self.alt, next_caps))
            }
            _ => None,
        }
    }

    const fn shift_active(self) -> bool {
        self.shift.is_active()
    }

    const fn ctrl_active(self) -> bool {
        self.ctrl.is_active()
    }

    const fn alt_active(self) -> bool {
        self.alt.is_active()
    }

    const fn caps_lock_active(self) -> bool {
        self.caps_lock
    }

    /// True when third-level `AltGr` composition should be attempted: standard Linux `RightAlt`
    /// OR Windows/WSLg/RDP `LeftCtrl + RightAlt`, never when `Shift`, `LeftAlt`, or `RightCtrl`
    /// is held.
    const fn alt_gr_chord(self) -> bool {
        self.alt.right && !self.alt.left && !self.shift.is_active() && !self.ctrl.right
    }

    const fn semantic(self) -> Modifiers {
        Modifiers::new(
            self.shift_active(),
            self.ctrl_active(),
            self.alt_active(),
            false,
        )
    }

    fn keystroke(self, cap: KeyCap, alt_gr_char: Option<char>) -> KeyStroke {
        if self.alt_gr_chord() {
            if let Some(ch) = alt_gr_char {
                return KeyStroke::new(KeyCode::Char(cap), Modifiers::ALT_GR, Some(ch));
            }
        }
        if self.ctrl_active() {
            return KeyStroke::new(
                KeyCode::Char(cap),
                Modifiers::CTRL.with_shift(self.shift_active()),
                None,
            );
        }
        if self.alt_active() {
            return KeyStroke::new(
                KeyCode::Char(cap),
                Modifiers::ALT.with_shift(self.shift_active()),
                None,
            );
        }
        let ch = cap.resolve_with_caps(self.shift_active(), self.caps_lock);
        KeyStroke::new(
            KeyCode::Char(cap),
            Modifiers::NONE.with_shift(self.shift_active()),
            Some(ch),
        )
    }
}

/// Encapsulated absolute pointer cursor scaled to [`PointerBounds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PointerCursor {
    bounds: PointerBounds,
    x: u32,
    y: u32,
}

impl PointerCursor {
    const fn new(bounds: PointerBounds) -> Self {
        Self { bounds, x: 0, y: 0 }
    }

    fn move_x(&mut self, raw: u32) {
        self.x = self.bounds.scale_x(raw);
    }

    fn move_y(&mut self, raw: u32) {
        self.y = self.bounds.scale_y(raw);
    }

    fn resize(&mut self, bounds: PointerBounds) {
        self.bounds = bounds;
        self.x = self.x.min(bounds.width.saturating_sub(1));
        self.y = self.y.min(bounds.height.saturating_sub(1));
    }

    const fn click(self) -> InputEvent {
        InputEvent::PointerClick {
            x: self.x,
            y: self.y,
        }
    }
}

/// [`InputSource`] decorator translating Linux evdev [`RawInputEvent`]s from `R` into
/// hardware-blind [`InputEvent`]s using a polymorphic [`Keymap`].
pub struct EvdevInputSource<R, K = UsQwertyKeymap> {
    origin: R,
    keymap: K,
    modifiers: ModifierKeys,
    cursor: PointerCursor,
}

impl<R, K> EvdevInputSource<R, K> {
    /// Primary code-free constructor with an explicit [`Keymap`].
    #[must_use]
    pub const fn with_keymap(origin: R, keymap: K, bounds: PointerBounds) -> Self {
        Self {
            origin,
            keymap,
            modifiers: ModifierKeys::new(),
            cursor: PointerCursor::new(bounds),
        }
    }

    /// Returns `true` if either Shift key is currently held.
    #[must_use]
    pub const fn shift_held(&self) -> bool {
        self.modifiers.shift_active()
    }

    /// Returns `true` if either Control key is currently held.
    #[must_use]
    pub const fn ctrl_held(&self) -> bool {
        self.modifiers.ctrl_active()
    }

    /// Returns `true` if either Alt key is currently held.
    #[must_use]
    pub const fn alt_held(&self) -> bool {
        self.modifiers.alt_active()
    }

    /// Returns `true` if `CapsLock` uppercase lock is currently toggled on.
    #[must_use]
    pub const fn caps_lock_active(&self) -> bool {
        self.modifiers.caps_lock_active()
    }

    /// Updates the display coordinate bounds used to scale absolute pointer events after a live
    /// display resize.
    pub fn resize(&mut self, bounds: PointerBounds) {
        self.cursor.resize(bounds);
    }

    /// Releases the inner raw event source.
    #[must_use]
    pub fn into_inner(self) -> R {
        self.origin
    }
}

impl<R> EvdevInputSource<R, UsQwertyKeymap> {
    /// Secondary constructor using the default [`UsQwertyKeymap`].
    #[must_use]
    pub const fn new(origin: R, bounds: PointerBounds) -> Self {
        Self::with_keymap(origin, UsQwertyKeymap::new(), bounds)
    }
}

impl<R, K: Keymap> EvdevInputSource<R, K> {
    fn absorb(&mut self, raw: RawInputEvent) -> Option<InputEvent> {
        match raw.ev_type() {
            evdev::EV_ABS => {
                match raw.code() {
                    evdev::ABS_X => self.cursor.move_x(raw.value()),
                    evdev::ABS_Y => self.cursor.move_y(raw.value()),
                    _ => {}
                }
                None
            }
            evdev::EV_KEY => self.absorb_key(raw.code(), raw.value()),
            _ => None,
        }
    }

    fn absorb_key(&mut self, code: u16, value: u32) -> Option<InputEvent> {
        if let Some(next) = self.modifiers.absorbed(code, value) {
            self.modifiers = next;
            return None;
        }
        if value == evdev::KEY_RELEASE {
            return None;
        }
        if code == evdev::BTN_LEFT {
            return Some(self.cursor.click());
        }
        let non_char = match code {
            evdev::KEY_ENTER | evdev::KEY_KPENTER => Some(KeyCode::Enter),
            evdev::KEY_ESC => Some(KeyCode::Escape),
            evdev::KEY_BACKSPACE => Some(KeyCode::Backspace),
            evdev::KEY_DELETE => Some(KeyCode::Delete),
            evdev::KEY_TAB => Some(KeyCode::Tab),
            evdev::KEY_HOME => Some(KeyCode::Home),
            evdev::KEY_END => Some(KeyCode::End),
            evdev::KEY_PAGEUP => Some(KeyCode::PageUp),
            evdev::KEY_PAGEDOWN => Some(KeyCode::PageDown),
            evdev::KEY_UP => Some(KeyCode::ArrowUp),
            evdev::KEY_DOWN => Some(KeyCode::ArrowDown),
            evdev::KEY_LEFT => Some(KeyCode::ArrowLeft),
            evdev::KEY_RIGHT => Some(KeyCode::ArrowRight),
            _ => None,
        };
        if let Some(key_code) = non_char {
            return Some(InputEvent::key(KeyStroke::new(
                key_code,
                self.modifiers.semantic(),
                None,
            )));
        }
        let cap = self.keymap.keycap(code)?;
        let alt_gr = self.keymap.decode_alt_gr(code);
        Some(InputEvent::key(self.modifiers.keystroke(cap, alt_gr)))
    }
}

impl<R, K> ResizableInput for EvdevInputSource<R, K> {
    fn resize(&mut self, bounds: PointerBounds) {
        self.cursor.resize(bounds);
    }
}

impl<R> LocalizedInput for EvdevInputSource<R, LocalizedKeymap> {
    fn set_language(&mut self, language: LanguageTag) {
        self.keymap = LocalizedKeymap::for_language(language);
    }
}

impl<R> LayoutInput for EvdevInputSource<R, LocalizedKeymap> {
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.keymap = LocalizedKeymap::for_layout(layout);
    }
}

impl<R: RawEventSource, K: Keymap> InputSource for EvdevInputSource<R, K> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        loop {
            let Some(raw) = self.origin.poll_raw()? else {
                return Ok(None);
            };
            if let Some(event) = self.absorb(raw) {
                return Ok(Some(event));
            }
        }
    }
}

/// [`InputSource`] decorator counting polled semantic [`InputEvent`]s.
pub struct CountedInputSource<S> {
    origin: S,
    events: u64,
}

impl<S> CountedInputSource<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S) -> Self {
        Self { origin, events: 0 }
    }

    /// Total semantic [`InputEvent`]s returned.
    #[must_use]
    pub const fn events(&self) -> u64 {
        self.events
    }

    /// Borrows the inner input source.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.origin
    }

    /// Releases the inner input source.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.origin
    }
}

impl<S: ResizableInput> ResizableInput for CountedInputSource<S> {
    fn resize(&mut self, bounds: PointerBounds) {
        self.origin.resize(bounds);
    }
}

impl<S: LocalizedInput> LocalizedInput for CountedInputSource<S> {
    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }
}

impl<S: LayoutInput> LayoutInput for CountedInputSource<S> {
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.origin.set_layout(layout);
    }
}

impl<S: InputSource> InputSource for CountedInputSource<S> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        let Some(event) = self.origin.poll_event()? else {
            return Ok(None);
        };
        self.events = self.events.saturating_add(1);
        Ok(Some(event))
    }
}

/// [`InputSource`] decorator recording every polled [`InputEvent`] into an [`InputAuditSink`].
pub struct AuditedInputSource<S, L> {
    origin: S,
    sink: L,
}

impl<S, L> AuditedInputSource<S, L> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: S, sink: L) -> Self {
        Self { origin, sink }
    }

    /// Borrows the audit sink.
    #[must_use]
    pub const fn sink(&self) -> &L {
        &self.sink
    }

    /// Borrows the inner input source.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.origin
    }

    /// Releases the inner input source and audit sink.
    #[must_use]
    pub fn into_parts(self) -> (S, L) {
        (self.origin, self.sink)
    }
}

impl<S: ResizableInput, L> ResizableInput for AuditedInputSource<S, L> {
    fn resize(&mut self, bounds: PointerBounds) {
        self.origin.resize(bounds);
    }
}

impl<S: LocalizedInput, L> LocalizedInput for AuditedInputSource<S, L> {
    fn set_language(&mut self, language: LanguageTag) {
        self.origin.set_language(language);
    }
}

impl<S: LayoutInput, L> LayoutInput for AuditedInputSource<S, L> {
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.origin.set_layout(layout);
    }
}

impl<S: InputSource, L: InputAuditSink> InputSource for AuditedInputSource<S, L> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        let Some(event) = self.origin.poll_event()? else {
            return Ok(None);
        };
        self.sink.record(event);
        Ok(Some(event))
    }
}

/// Named domain envelope composing [`AuditedInputSource`] and [`CountedInputSource`] around any
/// [`InputSource`] so callers avoid deep generic towers (`R15`).
pub struct ObservedInputSource<S, L> {
    inner: AuditedInputSource<CountedInputSource<S>, L>,
}

impl<S, L> ObservedInputSource<S, L> {
    const fn from_inner(inner: AuditedInputSource<CountedInputSource<S>, L>) -> Self {
        Self { inner }
    }

    /// Secondary constructor layering event counting and audit logging over `origin`.
    #[must_use]
    pub const fn new(origin: S, sink: L) -> Self {
        Self::from_inner(AuditedInputSource::new(
            CountedInputSource::new(origin),
            sink,
        ))
    }

    /// Borrows the underlying audit sink.
    #[must_use]
    pub const fn sink(&self) -> &L {
        self.inner.sink()
    }

    /// Total decoded events counted.
    #[must_use]
    pub const fn events_polled(&self) -> u64 {
        self.inner.inner().events()
    }
}

impl<S: ResizableInput, L> ResizableInput for ObservedInputSource<S, L> {
    fn resize(&mut self, bounds: PointerBounds) {
        self.inner.resize(bounds);
    }
}

impl<S: LocalizedInput, L> LocalizedInput for ObservedInputSource<S, L> {
    fn set_language(&mut self, language: LanguageTag) {
        self.inner.set_language(language);
    }
}

impl<S: LayoutInput, L> LayoutInput for ObservedInputSource<S, L> {
    fn set_layout(&mut self, layout: KeyboardLayout) {
        self.inner.set_layout(layout);
    }
}

impl<S: InputSource, L: InputAuditSink> InputSource for ObservedInputSource<S, L> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        self.inner.poll_event()
    }
}

/// Deterministic scripted [`RawEventSource`] fake for zero-hardware tests.
pub struct FakeRawEventSource<const N: usize> {
    events: [Option<RawInputEvent>; N],
    len: usize,
    cursor: usize,
}

impl<const N: usize> FakeRawEventSource<N> {
    /// Code-free primary constructor for an empty scripted raw source.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: [None; N],
            len: 0,
            cursor: 0,
        }
    }

    /// Appends a raw event to the scripted queue (returns `false` if full).
    pub fn push(&mut self, event: RawInputEvent) -> bool {
        if self.len >= N {
            return false;
        }
        self.events[self.len] = Some(event);
        self.len += 1;
        true
    }
}

impl<const N: usize> Default for FakeRawEventSource<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> RawEventSource for FakeRawEventSource<N> {
    fn poll_raw(&mut self) -> Result<Option<RawInputEvent>, InputFault> {
        if self.cursor >= self.len {
            return Ok(None);
        }
        let item = self.events[self.cursor];
        self.cursor += 1;
        Ok(item)
    }
}

/// Deterministic scripted [`InputSource`] fake for zero-hardware desktop tests.
pub struct FakeInputSource<const N: usize> {
    events: [Option<InputEvent>; N],
    len: usize,
    cursor: usize,
}

impl<const N: usize> FakeInputSource<N> {
    /// Code-free primary constructor for an empty scripted semantic input source.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: [None; N],
            len: 0,
            cursor: 0,
        }
    }

    /// Appends a semantic event to the scripted queue (returns `false` if full).
    pub fn push(&mut self, event: InputEvent) -> bool {
        if self.len >= N {
            return false;
        }
        self.events[self.len] = Some(event);
        self.len += 1;
        true
    }
}

impl<const N: usize> Default for FakeInputSource<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> InputSource for FakeInputSource<N> {
    fn poll_event(&mut self) -> Result<Option<InputEvent>, InputFault> {
        if self.cursor >= self.len {
            return Ok(None);
        }
        let item = self.events[self.cursor];
        self.cursor += 1;
        Ok(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_key<S: InputSource>(source: &mut S) -> KeyStroke {
        source
            .poll_event()
            .expect("poll ok")
            .expect("expected event")
            .as_key()
            .expect("expected key event")
    }

    #[test]
    fn evdev_translates_real_capslock_shift_and_enter_through_decorator_stack() {
        let mut raw = FakeRawEventSource::<16>::new();
        // CapsLock press + repeat + release toggles uppercase lock ONCE.
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_D))); // -> 'D'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_1))); // digits stay '1'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_A))); // Shift inverts CapsLock -> 'a'
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK))); // toggle off
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_D))); // -> 'd'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_ENTER)));

        let mut evdev =
            EvdevInputSource::new(NoRepeatRawSource::new(raw), PointerBounds::new(640, 480));
        {
            let mut source = ObservedInputSource::new(
                &mut evdev as &mut dyn InputSource,
                RingInputLog::<8>::new(),
            );
            assert_eq!(next_key(&mut source).text(), Some('D'));
        }
        assert!(evdev.caps_lock_active());
        {
            let mut source = ObservedInputSource::new(
                &mut evdev as &mut dyn InputSource,
                RingInputLog::<8>::new(),
            );
            assert_eq!(next_key(&mut source).text(), Some('1'));
            assert_eq!(next_key(&mut source).text(), Some('a'));
            assert_eq!(next_key(&mut source).text(), Some('d'));
            assert_eq!(
                source.poll_event(),
                Ok(Some(InputEvent::plain(KeyCode::Enter)))
            );
            assert_eq!(source.poll_event(), Ok(None));

            assert_eq!(source.events_polled(), 4);
            assert_eq!(source.sink().total(), 4);
            assert_eq!(
                source.sink().latest(),
                Some(InputEvent::plain(KeyCode::Enter))
            );
        }
        assert!(!evdev.caps_lock_active());
    }

    #[test]
    fn evdev_scales_tablet_abs_coordinates_into_pointer_click() {
        let mut raw = FakeRawEventSource::<4>::new();
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_X, 16_384)));
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_Y, 16_384)));
        assert!(raw.push(RawInputEvent::key_press(evdev::BTN_LEFT)));

        let mut source = EvdevInputSource::new(raw, PointerBounds::new(640, 480));
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::PointerClick { x: 320, y: 240 }))
        );
    }

    #[test]
    fn raw_event_decodes_little_endian_wire_format() {
        let bytes = [0x01, 0x00, 0x3a, 0x00, 0x01, 0x00, 0x00, 0x00];
        let ev = RawInputEvent::from_le_bytes(bytes);
        assert_eq!(ev, RawInputEvent::key_press(evdev::KEY_CAPSLOCK));
    }

    #[test]
    fn evdev_translates_ctrl_wasd_and_preserves_shift_for_ctrl_scale_chords() {
        let mut raw = FakeRawEventSource::<16>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTCTRL)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_W)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_A)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_S)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_D)));
        // DE-QWERTZ Ctrl+Shift+0 ('=') preserves Shift; unshifted Ctrl+0 stays '0'.
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_0)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_0)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTCTRL)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_D)));

        let mut source = EvdevInputSource::with_keymap(
            raw,
            LocalizedKeymap::de_qwertz(),
            PointerBounds::new(640, 480),
        );
        assert!(next_key(&mut source).is_ctrl_symbol('w'));
        assert!(source.ctrl_held());
        assert!(next_key(&mut source).is_ctrl_symbol('a'));
        assert!(next_key(&mut source).is_ctrl_symbol('s'));
        assert!(next_key(&mut source).is_ctrl_symbol('d'));

        let ctrl_shift_zero = next_key(&mut source);
        assert!(ctrl_shift_zero.is_ctrl_resolved('='));
        assert_eq!(ctrl_shift_zero.text(), None);

        let ctrl_zero = next_key(&mut source);
        assert!(!ctrl_zero.is_ctrl_resolved('='));
        assert_eq!(ctrl_zero.resolved_char(), Some('0'));

        assert_eq!(next_key(&mut source).text(), Some('d'));
        assert!(!source.ctrl_held());
        assert_eq!(source.poll_event(), Ok(None));
    }

    #[test]
    fn evdev_translates_alt_ad_and_us_alt_question_mark_chords() {
        let mut raw = FakeRawEventSource::<16>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_A)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_D)));
        // Both unshifted Alt+/ and shifted Alt+Shift+/ carry KeyCap('/', '?').
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SLASH)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SLASH)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_A)));

        let mut source = EvdevInputSource::new(raw, PointerBounds::new(640, 480));
        assert!(next_key(&mut source).is_alt_symbol('a'));
        assert!(source.alt_held());
        assert!(next_key(&mut source).is_alt_symbol('d'));
        assert!(next_key(&mut source).is_alt_symbol('?'));
        assert!(next_key(&mut source).is_alt_symbol('?'));
        assert_eq!(next_key(&mut source).text(), Some('a'));
        assert!(!source.alt_held());
        assert_eq!(source.poll_event(), Ok(None));
    }

    #[test]
    fn evdev_resize_updates_pointer_bounds_for_subsequent_clicks() {
        let mut raw = FakeRawEventSource::<8>::new();
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_X, 32_767)));
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_Y, 32_767)));
        assert!(raw.push(RawInputEvent::key_press(evdev::BTN_LEFT)));
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_X, 32_767)));
        assert!(raw.push(RawInputEvent::new(evdev::EV_ABS, evdev::ABS_Y, 32_767)));
        assert!(raw.push(RawInputEvent::key_press(evdev::BTN_LEFT)));

        let mut source = EvdevInputSource::new(raw, PointerBounds::new(1280, 720));
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::PointerClick { x: 1279, y: 719 }))
        );
        source.resize(PointerBounds::new(1920, 1080));
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::PointerClick { x: 1919, y: 1079 }))
        );
    }

    #[test]
    fn evdev_decodes_alt_tab_while_preserving_plain_tab_delete_home_end_and_numpad() {
        let mut raw = FakeRawEventSource::<16>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_TAB)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_TAB)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_DELETE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_HOME)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_END)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_PAGEUP)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_PAGEDOWN)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_KP7)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_KPPLUS)));

        let mut source = EvdevInputSource::new(raw, PointerBounds::new(640, 480));
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::alt_code(KeyCode::Tab)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Tab)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Delete)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Home)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::End)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::PageUp)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::PageDown)))
        );
        assert_eq!(next_key(&mut source).text(), Some('7'));
        assert_eq!(next_key(&mut source).text(), Some('+'));
        assert_eq!(source.poll_event(), Ok(None));
    }

    #[test]
    fn no_toggle_repeat_preserves_editing_repeat_and_blocks_toggle_and_alt_repeat() {
        let mut raw = FakeRawEventSource::<16>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_BACKSPACE)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_BACKSPACE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_W)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_W)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_ESC)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_ESC)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_A)));
        assert!(raw.push(RawInputEvent::key_repeat(evdev::KEY_A)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));

        let mut source = EvdevInputSource::new(
            NoToggleRepeatRawSource::new(raw),
            PointerBounds::new(640, 480),
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Backspace)))
        );
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Backspace)))
        );
        assert_eq!(next_key(&mut source).text(), Some('w'));
        assert_eq!(next_key(&mut source).text(), Some('w'));
        assert_eq!(
            source.poll_event(),
            Ok(Some(InputEvent::plain(KeyCode::Escape)))
        );
        assert!(next_key(&mut source).is_alt_symbol('a'));
        assert!(source.caps_lock_active());
        assert_eq!(source.poll_event(), Ok(None));
    }

    #[test]
    fn de_qwertz_keymap_handles_umlauts_linux_and_windows_altgr_alt_question_and_live_layout_switch(
    ) {
        let mut raw = FakeRawEventSource::<40>::new();
        // Initial EN (US-QWERTY)
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Z)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SEMICOLON)));
        // After switching to DE-QWERTZ:
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Z)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SEMICOLON)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTBRACE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        // Linux AltGr (RightAlt): Q -> '@', 7 -> '{', E -> '€', MINUS -> '\', 102ND -> '|'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Q)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_7)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_E)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_102ND)));
        // RightAlt + Shift + ß -> Alt+? shortcut (Shift disables AltGr backslash!)
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTSHIFT)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_RIGHTALT)));
        // Windows / WSLg / RDP AltGr emulation: LeftCtrl + RightAlt + Q -> '@'
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTCTRL)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Q)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTCTRL)));
        // LeftAlt + ß (without Shift) -> Alt+? shortcut via KeyCap('ß', '?')!
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_LEFTALT)));
        // Switch back to US-QWERTY via LayoutInput
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));

        let evdev = EvdevInputSource::with_keymap(
            raw,
            LocalizedKeymap::us_qwerty(),
            PointerBounds::new(640, 480),
        );
        let mut source = ObservedInputSource::new(evdev, RingInputLog::<8>::new());

        assert_eq!(next_key(&mut source).text(), Some('y'));
        assert_eq!(next_key(&mut source).text(), Some('z'));
        assert_eq!(next_key(&mut source).text(), Some(';'));

        // Live switch via LocalizedInput through Audited + Counted decorator stack!
        source.set_language(LanguageTag::DE_DE);
        assert_eq!(next_key(&mut source).text(), Some('z'));
        assert_eq!(next_key(&mut source).text(), Some('y'));
        assert_eq!(next_key(&mut source).text(), Some('ä'));
        assert_eq!(next_key(&mut source).text(), Some('ö'));
        assert_eq!(next_key(&mut source).text(), Some('ü'));
        assert_eq!(next_key(&mut source).text(), Some('ß'));
        assert_eq!(next_key(&mut source).text(), Some('?'));
        assert_eq!(next_key(&mut source).text(), Some('@'));
        assert_eq!(next_key(&mut source).text(), Some('{'));
        assert_eq!(next_key(&mut source).text(), Some('€'));
        assert_eq!(next_key(&mut source).text(), Some('\\'));
        assert_eq!(next_key(&mut source).text(), Some('|'));
        // RightAlt + Shift + ß -> Alt+?
        let right_alt_q = next_key(&mut source);
        assert!(right_alt_q.is_alt_symbol('?'));
        assert_eq!(right_alt_q.text(), None);
        // Windows / WSLg LeftCtrl + RightAlt + Q -> '@'
        let wslg_at = next_key(&mut source);
        assert_eq!(wslg_at.text(), Some('@'));
        assert!(wslg_at.modifiers().alt_gr());
        // LeftAlt + ß (no Shift) -> Alt+?
        let left_alt_ss = next_key(&mut source);
        assert!(left_alt_ss.is_alt_symbol('?'));
        assert_eq!(left_alt_ss.text(), None);

        // Live independent layout switch via LayoutInput
        source.set_layout(KeyboardLayout::UsQwerty);
        assert_eq!(next_key(&mut source).text(), Some('y'));
        assert_eq!(source.poll_event(), Ok(None));
    }

    #[test]
    fn capslock_honors_unicode_case_pairs_without_corrupting_eszett_punctuation() {
        let mut raw = FakeRawEventSource::<10>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_CAPSLOCK)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE))); // ä -> Ä
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_SEMICOLON))); // ö -> Ö
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_LEFTBRACE))); // ü -> Ü
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_MINUS))); // ß stays ß (NOT ?)

        let mut source = EvdevInputSource::with_keymap(
            raw,
            LocalizedKeymap::de_qwertz(),
            PointerBounds::new(640, 480),
        );
        assert_eq!(next_key(&mut source).text(), Some('Ä'));
        assert_eq!(next_key(&mut source).text(), Some('Ö'));
        assert_eq!(next_key(&mut source).text(), Some('Ü'));
        assert_eq!(next_key(&mut source).text(), Some('ß'));
        assert_eq!(source.poll_event(), Ok(None));
    }
}
