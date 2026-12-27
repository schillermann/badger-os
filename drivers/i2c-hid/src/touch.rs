//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap HID-over-I²C 1.0 single-finger
//! touchscreen polling driver ([`I2cHidTouch`]) emitting semantic [`TouchEvent`] taps and cursor
//! updates (`R3`, `R8`, `R14`).

#![forbid(unsafe_code)]

use badger_compositor::InputEvent;
use badger_x86_64::NanoClock;

use crate::descriptor::{
    I2cHidDescriptor, I2C_HID_DESC_LEN, MAX_INPUT_FRAME_LEN, MAX_REPORT_DESC_LEN,
};
use crate::i2c::{Deadline, I2cAddress, I2cBus, I2cFault};
use crate::report::TouchReportFormat;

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

/// Semantic single-finger touchscreen event emitted by [`I2cHidTouch::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchEvent {
    /// Finger touched down (rising edge of `Tip Switch`) -> semantic click at `(x, y)`.
    Tap { x: u32, y: u32 },
    /// Finger moved while held -> cursor tracking update at `(x, y)` without re-clicking.
    Move { x: u32, y: u32 },
    /// Finger lifted (falling edge of `Tip Switch`).
    Release,
}

impl TouchEvent {
    /// Converts a [`Self::Tap`] directly into a compositor [`InputEvent::PointerClick`].
    #[must_use]
    pub const fn into_click(self) -> Option<InputEvent> {
        match self {
            Self::Tap { x, y } => Some(InputEvent::PointerClick { x, y }),
            Self::Move { .. } | Self::Release => None,
        }
    }
}

/// Cohesive display & rising-edge contact tracking state owned by [`I2cHidTouch`].
#[derive(Clone, Copy, Debug)]
struct ContactTracker {
    width: u32,
    height: u32,
    tip_down: bool,
    last_x: u32,
    last_y: u32,
}

impl ContactTracker {
    const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            tip_down: false,
            last_x: width / 2,
            last_y: height / 2,
        }
    }

    fn update(&mut self, tip_down: bool, x: u32, y: u32) -> Option<TouchEvent> {
        let was_down = self.tip_down;
        self.tip_down = tip_down;
        if !tip_down {
            return was_down.then_some(TouchEvent::Release);
        }
        let moved = x != self.last_x || y != self.last_y;
        self.last_x = x;
        self.last_y = y;
        if !was_down {
            Some(TouchEvent::Tap { x, y })
        } else if moved {
            Some(TouchEvent::Move { x, y })
        } else {
            None
        }
    }
}

/// Pure safe polling HID-over-I²C 1.0 touchscreen driver (5 cohesive fields, code-free primary
/// constructor, zero heap, `R14`).
pub struct I2cHidTouch<B> {
    bus: B,
    addr: I2cAddress,
    descriptor: I2cHidDescriptor,
    format: TouchReportFormat,
    tracker: ContactTracker,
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
            tracker: ContactTracker::new(screen_width, screen_height),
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

    /// Polls one full HID-over-I²C Input Report frame (`descriptor.input_frame_len()` bytes, never
    /// truncated) and emits a semantic [`TouchEvent`] on tap rising edge or finger movement.
    ///
    /// Idle NACKs and empty `0x0000` / `0xFFFF` frames cleanly return `None`; up to 4 queued
    /// non-touch frames (e.g. Pen or vendor reports) are drained so they never mask touch input.
    pub fn poll(&mut self) -> Option<TouchEvent> {
        let frame_len = self.descriptor.input_frame_len();
        let mut frame = [0u8; MAX_INPUT_FRAME_LEN];
        for _ in 0..MAX_NON_TOUCH_FRAMES_PER_POLL {
            if self.bus.read(self.addr, &mut frame[..frame_len]).is_err() {
                return None;
            }
            let reported_len = usize::from(u16::from_le_bytes([frame[0], frame[1]]));
            if reported_len < 3 || reported_len > frame_len {
                return None;
            }
            if let Some(contact) = self.format.decode_contact(
                &frame[2..reported_len],
                self.tracker.width,
                self.tracker.height,
            ) {
                return self
                    .tracker
                    .update(contact.tip_down(), contact.x(), contact.y());
            }
        }
        None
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
        assert_eq!(touch.poll(), Some(TouchEvent::Tap { x: 1079, y: 359 }));
        assert_eq!(touch.poll(), None);
        assert_eq!(touch.poll(), Some(TouchEvent::Move { x: 1619, y: 719 }));
        assert_eq!(touch.poll(), Some(TouchEvent::Release));
        assert_eq!(touch.poll(), None);
        assert_eq!(touch.poll(), Some(TouchEvent::Tap { x: 1619, y: 719 }));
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

        assert_eq!(touch.poll(), Some(TouchEvent::Tap { x: 1079, y: 719 }));
    }
}
