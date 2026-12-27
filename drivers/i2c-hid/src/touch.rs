//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap HID-over-I²C 1.0 multi-touch
//! touchscreen polling driver ([`I2cHidTouch`]) emitting semantic [`TouchEvent`] taps, moves, and
//! releases keyed by [`TouchId`] (`R3`, `R8`, `R14`).

#![forbid(unsafe_code)]

use badger_compositor::{InputEvent, TouchId};
use badger_x86_64::NanoClock;

use crate::descriptor::{
    I2cHidDescriptor, I2C_HID_DESC_LEN, MAX_INPUT_FRAME_LEN, MAX_REPORT_DESC_LEN,
};
use crate::i2c::{Deadline, I2cAddress, I2cBus, I2cFault};
use crate::report::{TouchContact, TouchReportFormat};

/// Safe read-only `wHIDDescRegister` probe candidates (`0x0001` = N-trig/Surface, `0x0020` =
/// Elan/Synaptics, `0x0000` = generic), validated strictly against `0x001E / 0x0100`.
pub const HID_DESC_REG_CANDIDATES: [u16; 3] = [0x0001, 0x0020, 0x0000];

/// Post-`SET_POWER(ON)` wake settle time (`5 ms`).
const POWER_ON_SETTLE_NS: u64 = 5_000_000;
/// Minimum post-`RESET` firmware settle window (`100 ms` — avoids draining a pre-reset `0x0000`
/// before N-trig `NTRG0001` actually finishes its MCU reset).
const RESET_SETTLE_NS: u64 = 100_000_000;
/// Post-`RESET` sentinel poll cadence (`5 ms`).
const RESET_POLL_INTERVAL_NS: u64 = 5_000_000;
/// Post-`RESET` drain timeout (`300 ms` after `RESET_SETTLE_NS`).
const RESET_DRAIN_TIMEOUT_NS: u64 = 300_000_000;
/// Retry pause between transient post-reset Report Descriptor fetch retries (`20 ms`).
const REPORT_DESC_RETRY_NS: u64 = 20_000_000;
/// Maximum Report Descriptor fetch attempts after post-reset settle.
const REPORT_DESC_ATTEMPTS: usize = 3;
/// Maximum consecutive non-touch frames (e.g. Pen/Vendor reports) drained during one [`I2cHidTouch::poll`].
const MAX_NON_TOUCH_FRAMES_PER_POLL: usize = 4;
/// Maximum queued frames drained during one [`I2cHidTouch::poll_drained`] before yielding.
const MAX_DRAIN_FRAMES_PER_POLL: usize = 8;
/// Maximum simultaneous multi-touch contact IDs tracked without heap allocation.
const MAX_ACTIVE_CONTACTS: usize = 8;

/// Semantic multi-touch touchscreen event emitted by [`I2cHidTouch::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchEvent {
    /// Contact `id` touched down (rising edge of `Tip Switch`) at `(x, y)`.
    Tap { id: TouchId, x: u32, y: u32 },
    /// Contact `id` moved while held to `(x, y)` without re-clicking.
    Move { id: TouchId, x: u32, y: u32 },
    /// Contact `id` lifted (falling edge of `Tip Switch`).
    Release { id: TouchId },
}

impl TouchEvent {
    /// Converts a [`Self::Tap`] directly into a compositor [`InputEvent::PointerClick`].
    #[must_use]
    pub const fn into_click(self) -> Option<InputEvent> {
        match self {
            Self::Tap { x, y, .. } => Some(InputEvent::PointerClick { x, y }),
            Self::Move { .. } | Self::Release { .. } => None,
        }
    }
}

/// Active per-finger contact coordinate stored inside [`ActiveContacts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveContact {
    id: TouchId,
    x: u32,
    y: u32,
}

impl ActiveContact {
    const fn new(id: TouchId, x: u32, y: u32) -> Self {
        Self { id, x, y }
    }

    const fn moved_to(self, x: u32, y: u32) -> bool {
        self.x != x || self.y != y
    }
}

/// Closed state transition returned by [`ActiveContacts::touch_down`].
enum ContactTransition {
    Unchanged,
    Event(TouchEvent),
    EvictedAndTapped { evicted: TouchId, tap: TouchEvent },
}

/// Fixed-capacity FIFO table of currently pressed multi-touch contacts (evicts the oldest entry
/// when full and reports the evicted [`TouchId`] so downstream consumers always see its release).
#[derive(Clone, Copy, Debug)]
struct ActiveContacts {
    entries: [ActiveContact; MAX_ACTIVE_CONTACTS],
    len: usize,
}

impl ActiveContacts {
    const fn new(entries: [ActiveContact; MAX_ACTIVE_CONTACTS], len: usize) -> Self {
        Self { entries, len }
    }

    const fn empty() -> Self {
        Self::new(
            [ActiveContact::new(TouchId::PRIMARY, 0, 0); MAX_ACTIVE_CONTACTS],
            0,
        )
    }

    fn find(&self, id: TouchId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.id == id)
    }

    fn touch_down(&mut self, id: TouchId, x: u32, y: u32) -> ContactTransition {
        if let Some(pos) = self.find(id) {
            if self.entries[pos].moved_to(x, y) {
                self.entries[pos] = ActiveContact::new(id, x, y);
                return ContactTransition::Event(TouchEvent::Move { id, x, y });
            }
            return ContactTransition::Unchanged;
        }
        let contact = ActiveContact::new(id, x, y);
        let tap = TouchEvent::Tap { id, x, y };
        if self.len == MAX_ACTIVE_CONTACTS {
            let evicted = self.entries[0].id;
            self.entries.copy_within(1..MAX_ACTIVE_CONTACTS, 0);
            self.entries[MAX_ACTIVE_CONTACTS - 1] = contact;
            ContactTransition::EvictedAndTapped { evicted, tap }
        } else {
            self.entries[self.len] = contact;
            self.len += 1;
            ContactTransition::Event(tap)
        }
    }

    fn release(&mut self, id: TouchId) -> Option<TouchEvent> {
        let pos = self.find(id)?;
        self.entries.copy_within(pos + 1..self.len, pos);
        self.len -= 1;
        Some(TouchEvent::Release { id })
    }
}

/// Cohesive 4-field display & per-contact rising-edge state owned by [`I2cHidTouch`].
#[derive(Clone, Copy, Debug)]
struct TouchSurface {
    width: u32,
    height: u32,
    contacts: ActiveContacts,
    pending: Option<TouchEvent>,
}

impl TouchSurface {
    const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            contacts: ActiveContacts::empty(),
            pending: None,
        }
    }

    fn take_pending(&mut self) -> Option<TouchEvent> {
        self.pending.take()
    }

    fn decode_and_update(
        &mut self,
        format: &TouchReportFormat,
        payload: &[u8],
    ) -> Option<Option<TouchEvent>> {
        let contact = format.decode_contact(payload, self.width, self.height)?;
        Some(self.update(contact))
    }

    fn update(&mut self, contact: TouchContact) -> Option<TouchEvent> {
        let id = contact.contact_id().map_or(TouchId::PRIMARY, TouchId::new);
        if !contact.tip_down() {
            return self.contacts.release(id);
        }
        match self.contacts.touch_down(id, contact.x(), contact.y()) {
            ContactTransition::Unchanged => None,
            ContactTransition::Event(event) => Some(event),
            ContactTransition::EvictedAndTapped { evicted, tap } => {
                self.pending = Some(tap);
                Some(TouchEvent::Release { id: evicted })
            }
        }
    }
}

/// Outcome of reading a single raw HID-over-I²C frame from the hardware FIFO.
enum FrameRead {
    Empty,
    NonTouch,
    Touch(Option<TouchEvent>),
}

/// Bounded result of [`I2cHidTouch::poll_drained_within`], reporting any semantic [`TouchEvent`]
/// and the exact number of I²C frames consumed so callers can cap total bus time per tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TouchDrain {
    event: Option<TouchEvent>,
    frames_read: usize,
}

impl TouchDrain {
    const fn new(event: Option<TouchEvent>, frames_read: usize) -> Self {
        Self { event, frames_read }
    }

    /// Semantic [`TouchEvent`] produced during this drain, if any.
    #[must_use]
    pub const fn event(self) -> Option<TouchEvent> {
        self.event
    }

    /// Number of I²C frames read from the digitizer during this drain.
    #[must_use]
    pub const fn frames_read(self) -> usize {
        self.frames_read
    }
}

/// Pure safe polling HID-over-I²C 1.0 touchscreen driver (5 cohesive fields, code-free primary
/// constructor, zero heap, `R14`).
pub struct I2cHidTouch<B> {
    bus: B,
    addr: I2cAddress,
    descriptor: I2cHidDescriptor,
    format: TouchReportFormat,
    surface: TouchSurface,
}

impl<B> I2cHidTouch<B> {
    /// Code-free primary constructor binding an already-validated descriptor and report format.
    #[must_use]
    pub const fn new(
        bus: B,
        addr: I2cAddress,
        descriptor: I2cHidDescriptor,
        format: TouchReportFormat,
        screen_width: u32,
        screen_height: u32,
    ) -> Self {
        Self {
            bus,
            addr,
            descriptor,
            format,
            surface: TouchSurface::new(screen_width, screen_height),
        }
    }

    /// Validated HID-over-I²C descriptor discovered during initialization.
    #[must_use]
    pub const fn descriptor(&self) -> I2cHidDescriptor {
        self.descriptor
    }

    /// Validated 7-bit I²C target address.
    #[must_use]
    pub const fn address(&self) -> I2cAddress {
        self.addr
    }
}

impl<B: I2cBus> I2cHidTouch<B> {
    /// Executes the Microsoft HID-over-I²C 1.0 handshake over `bus`:
    /// 1. Probes read-only `wHIDDescRegister` candidates (`[0x0001, 0x0020, 0x0000]`).
    /// 2. Sends `SET_POWER(ON)`, waits for wake settle, sends `RESET`, waits for MCU reset settle,
    ///    and drains the `0x0000` sentinel.
    /// 3. Reads the HID Report Descriptor (with bounded post-reset retry) and parses Finger #1's
    ///    [`TouchReportFormat`].
    pub fn initialize(
        mut bus: B,
        addr: I2cAddress,
        clock: &dyn NanoClock,
        screen_width: u32,
        screen_height: u32,
    ) -> Result<Self, I2cFault> {
        let mut handshake = HidHandshake::new(&mut bus, addr, clock);
        let descriptor = handshake.probe_descriptor()?;
        handshake.power_on_and_reset(&descriptor)?;

        let mut report_desc = [0u8; MAX_REPORT_DESC_LEN];
        let report_len = descriptor.report_desc_len();
        handshake.read_report_descriptor(&descriptor, &mut report_desc[..report_len])?;
        let format = TouchReportFormat::from_hid_descriptor(&report_desc[..report_len])?;

        Ok(Self::new(
            bus,
            addr,
            descriptor,
            format,
            screen_width,
            screen_height,
        ))
    }

    fn read_frame(&mut self) -> FrameRead {
        let frame_len = self.descriptor.input_frame_len();
        let mut frame = [0u8; MAX_INPUT_FRAME_LEN];
        if self.bus.read(self.addr, &mut frame[..frame_len]).is_err() {
            return FrameRead::Empty;
        }
        let reported_len = usize::from(u16::from_le_bytes([frame[0], frame[1]]));
        if reported_len < 3 || reported_len > frame_len {
            return FrameRead::Empty;
        }
        match self
            .surface
            .decode_and_update(&self.format, &frame[2..reported_len])
        {
            Some(event) => FrameRead::Touch(event),
            None => FrameRead::NonTouch,
        }
    }

    /// Polls one full HID-over-I²C Input Report frame (`descriptor.input_frame_len()` bytes, never
    /// truncated) and emits a semantic [`TouchEvent`] on tap rising edge, finger movement, or lift.
    ///
    /// Idle NACKs and empty `0x0000` / `0xFFFF` frames cleanly return `None`; up to 4 queued
    /// non-touch frames (e.g. Pen or vendor reports) are drained so they never mask touch input.
    pub fn poll(&mut self) -> Option<TouchEvent> {
        if let Some(pending) = self.surface.take_pending() {
            return Some(pending);
        }
        for _ in 0..MAX_NON_TOUCH_FRAMES_PER_POLL {
            match self.read_frame() {
                FrameRead::Empty => return None,
                FrameRead::NonTouch => {}
                FrameRead::Touch(event) => return event,
            }
        }
        None
    }

    /// Drains up to `max_frames` queued HID-over-I²C frames (skipping non-touch reports and
    /// stationary holds), returning any semantic [`TouchEvent`] together with the exact I²C frame
    /// count consumed.
    pub fn poll_drained_within(&mut self, max_frames: usize) -> TouchDrain {
        if let Some(pending) = self.surface.take_pending() {
            return TouchDrain::new(Some(pending), 0);
        }
        let mut frames_read = 0usize;
        while frames_read < max_frames {
            frames_read += 1;
            match self.read_frame() {
                FrameRead::Empty => return TouchDrain::new(None, frames_read),
                FrameRead::NonTouch | FrameRead::Touch(None) => {}
                FrameRead::Touch(Some(event)) => return TouchDrain::new(Some(event), frames_read),
            }
        }
        TouchDrain::new(None, frames_read)
    }

    /// Drains up to [`MAX_DRAIN_FRAMES_PER_POLL`] queued HID-over-I²C frames until a semantic
    /// [`TouchEvent`] is produced or the hardware FIFO reports empty.
    pub fn poll_drained(&mut self) -> Option<TouchEvent> {
        self.poll_drained_within(MAX_DRAIN_FRAMES_PER_POLL).event()
    }
}

/// Cohesive 3-field HID-over-I²C 1.0 initialization handshake over an [`I2cBus`] (`R14`).
struct HidHandshake<'a, B> {
    bus: &'a mut B,
    addr: I2cAddress,
    clock: &'a dyn NanoClock,
}

impl<'a, B: I2cBus> HidHandshake<'a, B> {
    const fn new(bus: &'a mut B, addr: I2cAddress, clock: &'a dyn NanoClock) -> Self {
        Self { bus, addr, clock }
    }

    fn probe_descriptor(&mut self) -> Result<I2cHidDescriptor, I2cFault> {
        let mut last_err = I2cFault::InvalidDescriptor;
        for reg in HID_DESC_REG_CANDIDATES {
            let mut raw = [0u8; I2C_HID_DESC_LEN];
            match self.bus.write_read(self.addr, &reg.to_le_bytes(), &mut raw) {
                Ok(()) => match I2cHidDescriptor::from_bytes(&raw) {
                    Ok(desc) => return Ok(desc),
                    Err(err) => last_err = err,
                },
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }

    fn power_on_and_reset(&mut self, descriptor: &I2cHidDescriptor) -> Result<(), I2cFault> {
        self.bus.write(self.addr, &descriptor.power_on_cmd())?;
        Deadline::wait(self.clock, POWER_ON_SETTLE_NS);
        self.bus.write(self.addr, &descriptor.reset_cmd())?;
        Deadline::wait(self.clock, RESET_SETTLE_NS);

        let deadline = Deadline::start(self.clock, RESET_DRAIN_TIMEOUT_NS);
        let mut sentinel = [0u8; 2];
        while !deadline.is_expired() {
            if self.bus.read(self.addr, &mut sentinel).is_ok() && sentinel == [0x00, 0x00] {
                return Ok(());
            }
            Deadline::wait(self.clock, RESET_POLL_INTERVAL_NS);
        }
        Ok(())
    }

    fn read_report_descriptor(
        &mut self,
        descriptor: &I2cHidDescriptor,
        dst: &mut [u8],
    ) -> Result<(), I2cFault> {
        let reg = descriptor.report_desc_reg_bytes();
        let mut last_err = I2cFault::Timeout;
        for attempt in 0..REPORT_DESC_ATTEMPTS {
            if attempt > 0 {
                Deadline::wait(self.clock, REPORT_DESC_RETRY_NS);
            }
            match self.bus.write_read(self.addr, &reg, dst) {
                Ok(()) => return Ok(()),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }
}

#[cfg(test)]
mod tests {
    use badger_x86_64::FakeNanoClock;

    use super::*;
    use crate::i2c::FakeI2cBus;
    use crate::report::{AxisRange, BitField};

    const SIMPLE_TOUCH_DESC: &[u8] = &[
        0x05, 0x0D, 0x09, 0x04, 0xA1, 0x01, 0x85, 0x04, 0x09, 0x42, 0x15, 0x00, 0x25, 0x01, 0x75,
        0x01, 0x95, 0x01, 0x81, 0x02, 0x75, 0x07, 0x95, 0x01, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30,
        0x09, 0x31, 0x15, 0x00, 0x26, 0xE8, 0x03, 0x75, 0x10, 0x95, 0x02, 0x81, 0x02, 0xC0,
    ];

    fn raw_descriptor(
        report_desc_len: u16,
        input_reg: u16,
        frame_len: u16,
    ) -> [u8; I2C_HID_DESC_LEN] {
        let mut raw = [0u8; I2C_HID_DESC_LEN];
        raw[0..2].copy_from_slice(&0x001Eu16.to_le_bytes());
        raw[2..4].copy_from_slice(&0x0100u16.to_le_bytes());
        raw[4..6].copy_from_slice(&report_desc_len.to_le_bytes());
        raw[6..8].copy_from_slice(&0x0002u16.to_le_bytes());
        raw[8..10].copy_from_slice(&input_reg.to_le_bytes());
        raw[10..12].copy_from_slice(&frame_len.to_le_bytes());
        raw[16..18].copy_from_slice(&0x0005u16.to_le_bytes());
        raw[20..22].copy_from_slice(&0x1B96u16.to_le_bytes());
        raw[22..24].copy_from_slice(&0x1B05u16.to_le_bytes());
        raw
    }

    fn test_descriptor(frame_len: u16, report_desc_len: u16) -> I2cHidDescriptor {
        I2cHidDescriptor::from_bytes(&raw_descriptor(report_desc_len, 0x0003, frame_len)).unwrap()
    }

    fn test_format() -> TouchReportFormat {
        TouchReportFormat::new(
            Some(0x04),
            BitField::new(0, 1).unwrap(),
            AxisRange::new(BitField::new(8, 16).unwrap(), 0, 1000).unwrap(),
            AxisRange::new(BitField::new(24, 16).unwrap(), 0, 1000).unwrap(),
        )
    }

    #[test]
    fn poll_handles_nack_empty_frame_rising_edge_tap_move_and_release() {
        let mut bus = FakeI2cBus::<8, 4>::new();
        // 1. Idle NACK -> None
        bus.push_fault(I2cFault::Nack);
        // 2. Idle empty 0x0000 length -> None
        bus.push_reply(&[0x00, 0x00]);
        // 3. Finger down at (500, 250) out of 1000 -> Tap at (1079, 359) on 2160x1440
        let mut tap_frame = [0u8; 80];
        tap_frame[0..2].copy_from_slice(&8u16.to_le_bytes());
        tap_frame[2] = 0x04; // Report ID
        tap_frame[3] = 0x01; // Tip down
        tap_frame[4..6].copy_from_slice(&500u16.to_le_bytes());
        tap_frame[6..8].copy_from_slice(&250u16.to_le_bytes());
        bus.push_reply(&tap_frame);
        // 4. Held at same spot -> None (no duplicate tap!)
        bus.push_reply(&tap_frame);
        // 5. Held & moved to (750, 500) -> Move
        tap_frame[4..6].copy_from_slice(&750u16.to_le_bytes());
        tap_frame[6..8].copy_from_slice(&500u16.to_le_bytes());
        bus.push_reply(&tap_frame);
        // 6. Released -> Release (falling edge)
        tap_frame[3] = 0x00;
        bus.push_reply(&tap_frame);
        // 7. Repeated idle release frame -> None
        bus.push_reply(&tap_frame);
        // 8. New tap -> Tap again
        tap_frame[3] = 0x01;
        bus.push_reply(&tap_frame);

        let mut touch = I2cHidTouch::new(
            bus,
            I2cAddress::new(0x07).unwrap(),
            test_descriptor(80, 32),
            test_format(),
            2160,
            1440,
        );

        assert_eq!(touch.poll(), None);
        assert_eq!(touch.poll(), None);
        assert_eq!(
            touch.poll(),
            Some(TouchEvent::Tap {
                id: TouchId::PRIMARY,
                x: 1079,
                y: 359
            })
        );
        assert_eq!(touch.poll(), None);
        assert_eq!(
            touch.poll(),
            Some(TouchEvent::Move {
                id: TouchId::PRIMARY,
                x: 1619,
                y: 719
            })
        );
        assert_eq!(
            touch.poll(),
            Some(TouchEvent::Release {
                id: TouchId::PRIMARY
            })
        );
        assert_eq!(touch.poll(), None);
        assert_eq!(
            touch.poll(),
            Some(TouchEvent::Tap {
                id: TouchId::PRIMARY,
                x: 1619,
                y: 719
            })
        );
    }

    #[test]
    fn initialize_probes_descriptor_sends_power_reset_and_parses_report_descriptor() {
        let raw_desc = raw_descriptor(SIMPLE_TOUCH_DESC.len() as u16, 0x0003, 68);
        let mut bus = FakeI2cBus::<8, 4>::new();
        // Candidate 0x0001 succeeds immediately.
        bus.push_reply(&raw_desc);
        // Reset sentinel drained cleanly on first poll.
        bus.push_reply(&[0x00, 0x00]);
        // HID Report Descriptor payload.
        bus.push_reply(SIMPLE_TOUCH_DESC);

        let clock = FakeNanoClock::stepping(0, 1_000_000);
        let touch =
            I2cHidTouch::initialize(bus, I2cAddress::new(0x07).unwrap(), &clock, 2160, 1440)
                .unwrap();

        assert_eq!(touch.descriptor().vendor_id(), 0x1B96);
        assert_eq!(touch.descriptor().product_id(), 0x1B05);
        assert_eq!(touch.bus.write_count(), 2);
        assert_eq!(touch.bus.written(0), Some(&[0x05, 0x00, 0x00, 0x08][..]));
        assert_eq!(touch.bus.written(1), Some(&[0x05, 0x00, 0x00, 0x01][..]));
    }

    #[test]
    fn poll_drains_queued_non_touch_frame_and_initialize_retries_transient_nack() {
        let raw_desc = raw_descriptor(SIMPLE_TOUCH_DESC.len() as u16, 0x0000, 68);
        let mut bus = FakeI2cBus::<8, 4>::new();
        bus.push_reply(&raw_desc);
        bus.push_reply(&[0x00, 0x00]); // reset sentinel
        bus.push_fault(I2cFault::Nack); // transient post-reset NACK on Report Desc attempt 1
        bus.push_reply(SIMPLE_TOUCH_DESC); // Report Desc attempt 2 succeeds

        // Queued non-touch Pen/Vendor frame (ID 0x01) followed by real Touch tap (ID 0x04).
        let mut pen_frame = [0u8; 68];
        pen_frame[0..2].copy_from_slice(&8u16.to_le_bytes());
        pen_frame[2] = 0x01;
        bus.push_reply(&pen_frame);

        let mut tap_frame = [0u8; 68];
        tap_frame[0..2].copy_from_slice(&8u16.to_le_bytes());
        tap_frame[2] = 0x04;
        tap_frame[3] = 0x01;
        tap_frame[4..6].copy_from_slice(&500u16.to_le_bytes());
        tap_frame[6..8].copy_from_slice(&500u16.to_le_bytes());
        bus.push_reply(&tap_frame);

        let clock = FakeNanoClock::stepping(0, 1_000_000);
        let mut touch =
            I2cHidTouch::initialize(bus, I2cAddress::new(0x60).unwrap(), &clock, 2160, 1440)
                .unwrap();

        assert_eq!(
            touch.poll(),
            Some(TouchEvent::Tap {
                id: TouchId::PRIMARY,
                x: 1079,
                y: 719
            })
        );
    }

    #[test]
    fn multi_contact_overlapping_taps_and_poll_drained_emit_independent_touch_ids() {
        let format = TouchReportFormat::from_fields(
            Some(0x04),
            BitField::new(0, 1).unwrap(),
            Some(BitField::new(8, 8).unwrap()),
            AxisRange::new(BitField::new(16, 16).unwrap(), 0, 1000).unwrap(),
            AxisRange::new(BitField::new(32, 16).unwrap(), 0, 1000).unwrap(),
        );
        let make_frame = |tip: u8, id: u8, x: u16, y: u16| {
            let mut f = [0u8; 80];
            f[0..2].copy_from_slice(&9u16.to_le_bytes());
            f[2] = 0x04;
            f[3] = tip;
            f[4] = id;
            f[5..7].copy_from_slice(&x.to_le_bytes());
            f[7..9].copy_from_slice(&y.to_le_bytes());
            f
        };

        let f1 = TouchId::new(1);
        let f2 = TouchId::new(2);
        let mut bus = FakeI2cBus::<16, 4>::new();
        // Finger 1 presses key A (id=1).
        bus.push_reply(&make_frame(1, 1, 200, 800));
        // Stationary hold on Finger 1 (skipped by poll_drained).
        bus.push_reply(&make_frame(1, 1, 200, 800));
        // Finger 2 presses key W (id=2) BEFORE Finger 1 lifts -> independent Tap { id: f2 }.
        bus.push_reply(&make_frame(1, 2, 300, 700));
        // Finger 1 moves and lifts -> independent Move { id: f1 } and Release { id: f1 }.
        bus.push_reply(&make_frame(1, 1, 205, 800));
        bus.push_reply(&make_frame(0, 1, 205, 800));
        // Finger 2 lifts -> Release { id: f2 }.
        bus.push_reply(&make_frame(0, 2, 300, 700));

        let mut touch = I2cHidTouch::new(
            bus,
            I2cAddress::new(0x07).unwrap(),
            test_descriptor(80, 32),
            format,
            1001,
            1001,
        );

        assert_eq!(
            touch.poll_drained(),
            Some(TouchEvent::Tap {
                id: f1,
                x: 200,
                y: 800
            })
        );
        assert_eq!(
            touch.poll_drained(),
            Some(TouchEvent::Tap {
                id: f2,
                x: 300,
                y: 700
            })
        );
        assert_eq!(
            touch.poll_drained(),
            Some(TouchEvent::Move {
                id: f1,
                x: 205,
                y: 800
            })
        );
        assert_eq!(touch.poll_drained(), Some(TouchEvent::Release { id: f1 }));
        assert_eq!(touch.poll_drained(), Some(TouchEvent::Release { id: f2 }));
        assert_eq!(touch.poll_drained(), None);
    }

    #[test]
    fn ninth_contact_evicts_oldest_with_release_before_emitting_new_tap() {
        let format = TouchReportFormat::from_fields(
            Some(0x04),
            BitField::new(0, 1).unwrap(),
            Some(BitField::new(8, 8).unwrap()),
            AxisRange::new(BitField::new(16, 16).unwrap(), 0, 1000).unwrap(),
            AxisRange::new(BitField::new(32, 16).unwrap(), 0, 1000).unwrap(),
        );
        let make_frame = |tip: u8, id: u8, x: u16, y: u16| {
            let mut f = [0u8; 80];
            f[0..2].copy_from_slice(&9u16.to_le_bytes());
            f[2] = 0x04;
            f[3] = tip;
            f[4] = id;
            f[5..7].copy_from_slice(&x.to_le_bytes());
            f[7..9].copy_from_slice(&y.to_le_bytes());
            f
        };

        let mut bus = FakeI2cBus::<16, 4>::new();
        for id in 1u8..=9u8 {
            bus.push_reply(&make_frame(1, id, u16::from(id) * 100, 500));
        }

        let mut touch = I2cHidTouch::new(
            bus,
            I2cAddress::new(0x07).unwrap(),
            test_descriptor(80, 32),
            format,
            1001,
            1001,
        );

        for id in 1u8..=8u8 {
            assert_eq!(
                touch.poll_drained(),
                Some(TouchEvent::Tap {
                    id: TouchId::new(u16::from(id)),
                    x: u32::from(id) * 100,
                    y: 500,
                })
            );
        }
        // 9th contact evicts oldest (id=1): Release(1) is emitted first, then Tap(9).
        assert_eq!(
            touch.poll_drained(),
            Some(TouchEvent::Release {
                id: TouchId::new(1)
            })
        );
        assert_eq!(
            touch.poll_drained(),
            Some(TouchEvent::Tap {
                id: TouchId::new(9),
                x: 900,
                y: 500,
            })
        );
        assert_eq!(touch.poll_drained(), None);
    }
}
