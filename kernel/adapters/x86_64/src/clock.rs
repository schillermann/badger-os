//! Cached CMOS RTC `HH:MM` wall-clock adapter parameterized over [`PortBus`] (`R16`),
//! shared by both [`crate::desktop`] and the graphical [`crate::updater`].

use badger_x86_64::{BoundedPortBus, CmosRtc, PortBus, RTC_INDEX_PORT, RTC_PORT_SPAN};

use crate::HardwarePortBus;

/// APIC timer ticks between CMOS RTC status-bar polls (`100 Hz` -> once per second).
const RTC_POLL_INTERVAL_TICKS: u64 = 100;

/// Type alias for the live bare-metal CMOS RTC port window (`0x70..=0x71`).
pub(crate) type X86RtcPort = BoundedPortBus<HardwarePortBus>;

/// Cached CMOS RTC `HH:MM` wall-clock formatter with a code-free primary constructor, zero
/// hardware I/O during construction, and honest empty representation (`""`) until a real RTC
/// sample succeeds (never fabricating `"00:00"`).
pub(crate) struct LiveRtcClock<P = X86RtcPort> {
    rtc: CmosRtc<P>,
    buf: [u8; 5],
    len: usize,
    last_poll_tick: u64,
}

impl<P> LiveRtcClock<P> {
    /// Code-free primary constructor injecting `port` and the initial APIC `start_tick`.
    pub(crate) const fn new(port: P, start_tick: u64) -> Self {
        Self {
            rtc: CmosRtc::new(port),
            buf: [0; 5],
            len: 0,
            last_poll_tick: start_tick,
        }
    }

    /// Borrowed `HH:MM` wall-clock label, or `""` when no valid CMOS RTC reading is available.
    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl LiveRtcClock<X86RtcPort> {
    /// Secondary code-free constructor bound to the bounded CMOS RTC port window (`0x70..=0x71`).
    pub(crate) const fn cmos(start_tick: u64) -> Self {
        Self::new(
            BoundedPortBus::new(HardwarePortBus, RTC_INDEX_PORT, RTC_PORT_SPAN),
            start_tick,
        )
    }
}

impl<P: PortBus> LiveRtcClock<P> {
    /// Explicitly reads the CMOS RTC once, returning `true` when the displayed `HH:MM` changed.
    pub(crate) fn refresh_now(&mut self) -> bool {
        let Ok(time) = self.rtc.read_time() else {
            return false;
        };
        let mut next = [0u8; 5];
        let _ = time.format_hh_mm(&mut next);
        if self.len == next.len() && self.buf == next {
            return false;
        }
        self.buf = next;
        self.len = next.len();
        true
    }

    /// Polls the CMOS RTC when at least [`RTC_POLL_INTERVAL_TICKS`] elapsed since the last poll.
    pub(crate) fn poll_if_due(&mut self, current_tick: u64) -> bool {
        if current_tick.saturating_sub(self.last_poll_tick) < RTC_POLL_INTERVAL_TICKS {
            return false;
        }
        self.last_poll_tick = current_tick;
        self.refresh_now()
    }
}
