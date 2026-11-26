use badger_core::{Console, SafeSerialConsole};

use crate::mmio::MmioRegion;

/// UART Data Register offset.
const UART_DR: usize = 0x00;
/// UART Flag Register offset.
const UART_FR: usize = 0x18;
/// Transmit FIFO full flag (`TXFF`, bit 5).
const UART_FR_TXFF: u32 = 1 << 5;

/// ARM PrimeCell PL011 UART raw byte console peripheral.
///
/// Responsible strictly for polling the hardware FIFO and writing raw bytes;
/// sanitization and `CRLF` line endings are composed via [`VirtConsole`] / [`SafeSerialConsole`].
pub struct Pl011 {
    region: MmioRegion,
}

impl Pl011 {
    /// Code-free constructor binding `Pl011` to `region`.
    pub const fn new(region: MmioRegion) -> Self {
        Self { region }
    }
}

impl Console for Pl011 {
    fn put(&mut self, byte: u8) {
        // SAFETY: `self.region` points to the board's PL011 MMIO frame (`0x0900_0000..0x0900_1000`
        // on QEMU `virt`), and `UART_FR`/`UART_DR` are aligned 32-bit PL011 registers.
        unsafe {
            while self.region.read_u32(UART_FR) & UART_FR_TXFF != 0 {
                core::hint::spin_loop();
            }
            self.region.write_u32(UART_DR, u32::from(byte));
        }
    }
}

/// Envelope binding a [`Pl011`] UART inside [`SafeSerialConsole`] (`SanitizedConsole` + `CrLfConsole`).
pub struct VirtConsole {
    inner: SafeSerialConsole<Pl011>,
}

impl VirtConsole {
    const fn from_inner(inner: SafeSerialConsole<Pl011>) -> Self {
        Self { inner }
    }

    /// Secondary constructor creating the sanitized `CRLF` QEMU `virt` serial console.
    pub const fn new(region: MmioRegion) -> Self {
        Self::from_inner(SafeSerialConsole::new(Pl011::new(region)))
    }
}

impl Console for VirtConsole {
    fn put(&mut self, byte: u8) {
        self.inner.put(byte);
    }
}
