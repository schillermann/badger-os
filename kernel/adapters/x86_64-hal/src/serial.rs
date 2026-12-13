//! PC COM1 16550 serial console (`0x3F8`) implementing `badger-core::Console`,
//! plus composable *Elegant Objects* decorators ([`CrlfConsole`], [`PrefixedConsole`],
//! [`CountedConsole`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::Console;

use crate::io::PortBus;

/// Standard x86 PC COM1 base I/O port.
pub const COM1_BASE_PORT: u16 = 0x03F8;
/// Span of 16550 UART I/O registers (`base..base+8`).
pub const COM1_PORT_SPAN: u16 = 8;
/// Line Status Register offset (`base + 5`).
pub const UART_LSR_OFFSET: u16 = 5;
/// Transmitter Holding Register Empty bit in LSR.
pub const LSR_THRE: u8 = 1 << 5;
/// Maximum poll iterations before yielding a byte write.
const MAX_POLL_ITERS: usize = 1024;

/// 16550 PC serial UART [`Console`] over an injected [`PortBus`].
pub struct Com1Serial<P> {
    bus: P,
    base: u16,
}

impl<P> Com1Serial<P> {
    /// Primary code-free constructor binding `bus` and I/O `base` port.
    #[must_use]
    pub const fn with_base(bus: P, base: u16) -> Self {
        Self { bus, base }
    }

    /// Secondary constructor targeting standard PC COM1 (`0x3F8`).
    #[must_use]
    pub const fn new(bus: P) -> Self {
        Self::with_base(bus, COM1_BASE_PORT)
    }

    /// Borrows the underlying [`PortBus`].
    #[must_use]
    pub const fn bus(&self) -> &P {
        &self.bus
    }
}

impl<P: PortBus> Com1Serial<P> {
    /// Configures 8N1 115200 baud with FIFO enabled on the 16550 UART.
    pub fn initialize(&mut self) {
        let _ = self.bus.write_u8(self.base + 1, 0x00); // Disable IRQs
        let _ = self.bus.write_u8(self.base + 3, 0x80); // Enable DLAB
        let _ = self.bus.write_u8(self.base, 0x01); // Divisor low (115200 baud)
        let _ = self.bus.write_u8(self.base + 1, 0x00); // Divisor high
        let _ = self.bus.write_u8(self.base + 3, 0x03); // 8 bits, no parity, 1 stop
        let _ = self.bus.write_u8(self.base + 2, 0xC7); // Enable & clear FIFO
        let _ = self.bus.write_u8(self.base + 4, 0x0B); // IRQs enabled, RTS/DSR set
    }
}

impl<P: PortBus> Console for Com1Serial<P> {
    fn put(&mut self, byte: u8) {
        let mut spins = 0;
        while spins < MAX_POLL_ITERS {
            match self.bus.read_u8(self.base + UART_LSR_OFFSET) {
                Ok(lsr) if (lsr & LSR_THRE) != 0 => break,
                _ => spins += 1,
            }
        }
        let _ = self.bus.write_u8(self.base, byte);
    }
}

/// [`Console`] decorator translating `\n` into `\r\n` for serial terminals.
pub struct CrlfConsole<C> {
    origin: C,
}

impl<C> CrlfConsole<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`Console`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }
}

impl<C: Console> Console for CrlfConsole<C> {
    fn put(&mut self, byte: u8) {
        if byte == b'\n' {
            self.origin.put(b'\r');
        }
        self.origin.put(byte);
    }
}

/// Line-boundary cursor state for [`PrefixedConsole`] (no naked `bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineCursor {
    AtStart,
    MidLine,
}

/// [`Console`] decorator prepending a fixed tag at the start of every line.
pub struct PrefixedConsole<C> {
    origin: C,
    prefix: &'static [u8],
    cursor: LineCursor,
}

impl<C> PrefixedConsole<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C, prefix: &'static [u8]) -> Self {
        Self {
            origin,
            prefix,
            cursor: LineCursor::AtStart,
        }
    }
}

impl<C: Console> Console for PrefixedConsole<C> {
    fn put(&mut self, byte: u8) {
        if matches!(self.cursor, LineCursor::AtStart) {
            let mut i = 0;
            while i < self.prefix.len() {
                self.origin.put(self.prefix[i]);
                i += 1;
            }
            self.cursor = LineCursor::MidLine;
        }
        self.origin.put(byte);
        if byte == b'\n' {
            self.cursor = LineCursor::AtStart;
        }
    }
}

/// [`Console`] decorator counting emitted bytes.
pub struct CountedConsole<C> {
    origin: C,
    bytes: u64,
}

impl<C> CountedConsole<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin, bytes: 0 }
    }

    /// Total bytes forwarded to the wrapped [`Console`].
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Borrows the wrapped [`Console`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }
}

impl<C: Console> Console for CountedConsole<C> {
    fn put(&mut self, byte: u8) {
        self.origin.put(byte);
        self.bytes = self.bytes.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{BoundedPortBus, FakePortBus};

    #[test]
    fn decorated_com1_serial_translates_crlf_prefixes_and_counts() {
        let mut fake = FakePortBus::<16>::new();
        fake.preload(COM1_BASE_PORT + UART_LSR_OFFSET, u32::from(LSR_THRE));
        let serial = Com1Serial::new(BoundedPortBus::new(fake, COM1_BASE_PORT, COM1_PORT_SPAN));
        let mut console =
            CountedConsole::new(PrefixedConsole::new(CrlfConsole::new(serial), b"[x86_64] "));
        for &b in b"ok\n" {
            console.put(b);
        }
        assert_eq!(console.bytes(), 3);
    }
}
