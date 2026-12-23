//! NS16550A UART console driver and composable [`Console`] decorators for QEMU RISC-V 64 `virt`.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::Console;

use crate::mmio::{BoundedMmio, MmioBus};

/// NS16550A register byte offsets (1-byte register stride on QEMU RISC-V `virt` `0x1000_0000`).
pub const UART_THR: usize = 0x00;
pub const UART_IER: usize = 0x01;
pub const UART_FCR: usize = 0x02;
pub const UART_LCR: usize = 0x03;
pub const UART_LSR: usize = 0x05;

/// LSR bit 5: Transmit Holding Register Empty (ready for next byte).
pub const LSR_THRE: u8 = 1 << 5;
/// LCR 8N1 word length (8 data bits, no parity, 1 stop bit).
const LCR_8N1: u8 = 0x03;
/// FCR FIFO enable + clear RX/TX FIFOs.
const FCR_ENABLE_CLEAR: u8 = 0x07;
/// Default NS16550A register aperture span on QEMU `virt`.
pub const UART_SPAN_BYTES: usize = 0x100;
/// Bounded spin iterations while polling `LSR.THRE` so dead hardware cannot hang forever.
const MAX_TX_POLLS: usize = 100_000;

/// NS16550A UART driver implementing [`badger_core::Console`] over any [`MmioBus`].
#[derive(Clone, Debug)]
pub struct Ns16550Uart<B> {
    bus: BoundedMmio<B>,
}

impl<B: MmioBus> Ns16550Uart<B> {
    /// Code-free primary constructor wrapping `bus` within the 256-byte NS16550A register aperture.
    #[must_use]
    pub const fn new(bus: B) -> Self {
        Self {
            bus: BoundedMmio::new(bus, UART_SPAN_BYTES),
        }
    }

    /// Initializes the UART to 8N1 polling mode with FIFOs enabled and interrupts masked.
    pub fn initialize(&mut self) {
        let _ = self.bus.write_u8(UART_IER, 0x00);
        let _ = self.bus.write_u8(UART_LCR, LCR_8N1);
        let _ = self.bus.write_u8(UART_FCR, FCR_ENABLE_CLEAR);
    }

    /// Borrows the underlying bounded MMIO bus.
    #[must_use]
    pub const fn bus(&self) -> &BoundedMmio<B> {
        &self.bus
    }

    fn wait_tx_ready(&self) {
        for _ in 0..MAX_TX_POLLS {
            if let Ok(lsr) = self.bus.read_u8(UART_LSR) {
                if (lsr & LSR_THRE) != 0 {
                    return;
                }
            } else {
                return;
            }
        }
    }
}

impl<B: MmioBus> Console for Ns16550Uart<B> {
    fn put(&mut self, byte: u8) {
        self.wait_tx_ready();
        let _ = self.bus.write_u8(UART_THR, byte);
    }
}

/// [`Console`] decorator translating bare `\n` newlines into `\r\n` for serial terminals.
#[derive(Clone, Copy, Debug)]
pub struct CrlfConsole<C> {
    origin: C,
}

impl<C> CrlfConsole<C> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped console.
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

/// [`Console`] decorator prefixing every new line with a static architectural tag.
#[derive(Clone, Copy, Debug)]
pub struct PrefixedConsole<'a, C> {
    prefix: &'a str,
    origin: C,
    at_line_start: bool,
}

impl<'a, C> PrefixedConsole<'a, C> {
    /// Code-free primary constructor wrapping `origin` with line `prefix`.
    #[must_use]
    pub const fn new(prefix: &'a str, origin: C) -> Self {
        Self {
            prefix,
            origin,
            at_line_start: true,
        }
    }

    /// Borrows the wrapped console.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }
}

impl<C: Console> Console for PrefixedConsole<'_, C> {
    fn put(&mut self, byte: u8) {
        if self.at_line_start {
            for &b in self.prefix.as_bytes() {
                self.origin.put(b);
            }
            self.at_line_start = false;
        }
        self.origin.put(byte);
        if byte == b'\n' {
            self.at_line_start = true;
        }
    }
}

/// [`Console`] telemetry decorator counting emitted bytes and completed lines.
#[derive(Clone, Copy, Debug)]
pub struct CountedConsole<C> {
    origin: C,
    bytes: u64,
    lines: u64,
}

impl<C> CountedConsole<C> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self {
            origin,
            bytes: 0,
            lines: 0,
        }
    }

    /// Total bytes emitted through this console.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Total newline-terminated lines emitted through this console.
    #[must_use]
    pub const fn lines(&self) -> u64 {
        self.lines
    }

    /// Borrows the wrapped console.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }
}

impl<C: Console> Console for CountedConsole<C> {
    fn put(&mut self, byte: u8) {
        self.origin.put(byte);
        self.bytes = self.bytes.saturating_add(1);
        if byte == b'\n' {
            self.lines = self.lines.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmio::FakeMmioBus;
    use badger_core::FakeConsole;

    #[test]
    fn ns16550_initializes_8n1_fifo_and_transmits_when_lsr_thre_set() {
        let mut raw = FakeMmioBus::<UART_SPAN_BYTES>::new();
        raw.bytes_mut()[UART_LSR] = LSR_THRE;
        let mut uart = Ns16550Uart::new(raw);
        uart.initialize();
        assert_eq!(uart.bus().inner().bytes()[UART_IER], 0x00);
        assert_eq!(uart.bus().inner().bytes()[UART_LCR], LCR_8N1);
        assert_eq!(uart.bus().inner().bytes()[UART_FCR], FCR_ENABLE_CLEAR);

        uart.put(b'B');
        assert_eq!(uart.bus().inner().bytes()[UART_THR], b'B');
    }

    #[test]
    fn console_decorators_compose_prefix_crlf_and_byte_line_counting() {
        let mut raw = FakeConsole::<64>::new();
        let (bytes, lines) = {
            let mut crlf = CrlfConsole::new(&mut raw as &mut dyn Console);
            let mut prefixed = PrefixedConsole::new("[rv64] ", &mut crlf as &mut dyn Console);
            let mut console = CountedConsole::new(&mut prefixed as &mut dyn Console);
            for &b in b"boot\nok\n" {
                console.put(b);
            }
            (console.bytes(), console.lines())
        };
        assert_eq!(bytes, 8);
        assert_eq!(lines, 2);
        assert_eq!(raw.text().unwrap(), "[rv64] boot\r\n[rv64] ok\r\n");
    }
}
