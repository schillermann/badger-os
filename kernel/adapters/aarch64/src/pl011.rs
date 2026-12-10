use badger_core::{Console, SafeSerialConsole};
#[cfg(feature = "profile-headless")]
use badger_shell::{ByteSink, ByteSource};

use crate::mmio::MmioRegion;

/// UART Data Register offset.
const UART_DR: usize = 0x00;
/// UART Flag Register offset.
const UART_FR: usize = 0x18;
/// Receive FIFO empty flag (`RXFE`, bit 4).
#[cfg(feature = "profile-headless")]
const UART_FR_RXFE: u32 = 1 << 4;
/// Transmit FIFO full flag (`TXFF`, bit 5).
const UART_FR_TXFF: u32 = 1 << 5;

/// Minimal early-boot, panic-handler, and interactive serial PL011 UART sink/source inside
/// `adapter-aarch64`.
///
/// The full, capability-confined, interrupt-driven PL011 UART driver (`MmioCap` + `IrqCap` SPI 33)
/// runs in unprivileged `EL0` under `drivers/pl011` (`badger-driver-pl011`). This minimal kernel
/// sink exists strictly for pre-user-space bootstrap diagnostics, interactive bring-up console,
/// and panic reporting.
pub struct Pl011 {
    region: MmioRegion,
}

impl Pl011 {
    /// Code-free constructor binding `Pl011` to `region`.
    pub const fn new(region: MmioRegion) -> Self {
        Self { region }
    }

    /// Reads one byte from the PL011 RX FIFO if available without blocking.
    #[cfg(feature = "profile-headless")]
    pub fn try_get(&self) -> Option<u8> {
        // SAFETY: `self.region` points to the board's PL011 MMIO frame (`0x0900_0000..0x0900_1000`
        // on QEMU `virt`), and `UART_FR`/`UART_DR` are aligned 32-bit PL011 registers.
        unsafe {
            if self.region.read_u32(UART_FR) & UART_FR_RXFE != 0 {
                None
            } else {
                Some((self.region.read_u32(UART_DR) & 0xFF) as u8)
            }
        }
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

#[cfg(feature = "profile-headless")]
impl ByteSource for Pl011 {
    fn read_byte(&mut self) -> Option<u8> {
        loop {
            if let Some(byte) = self.try_get() {
                return Some(byte);
            }
            // SAFETY: `wfi` halts the core until the next interrupt (10 ms Generic Timer tick or
            // peripheral IRQ) so waiting for interactive UART input does not busy-spin QEMU.
            unsafe {
                core::arch::asm!("wfi", options(nomem, nostack, preserves_flags));
            }
        }
    }
}

#[cfg(feature = "profile-headless")]
impl ByteSink for Pl011 {
    fn write_byte(&mut self, byte: u8) {
        self.put(byte);
    }

    fn flush(&mut self) {}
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
