use core::panic::PanicInfo;

use badger_core::{Console, Kernel, Machine, Scribe, TaggedConsole};

use crate::mmio::MmioRegion;

/// Decorator reporting early AArch64 `_start` and PL011 hardware bring-up before `origin.boot(...)`.
pub struct Aarch64BootKernel<K> {
    uart_region: MmioRegion,
    origin: K,
}

impl<K> Aarch64BootKernel<K> {
    /// Wraps `origin` with AArch64 early-boot hardware diagnostics.
    pub const fn new(uart_region: MmioRegion, origin: K) -> Self {
        Self {
            uart_region,
            origin,
        }
    }
}

impl<K: Kernel> Kernel for Aarch64BootKernel<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Scribe::new(TaggedConsole::new(&mut *console, "[BOOT] "))
            .println("_start configured EL1, FP/SIMD, stack & .bss");

        Scribe::new(TaggedConsole::new(&mut *console, "[UART] "))
            .inscribe_line(format_args!("PL011 active at {}", self.uart_region));

        self.origin.boot(console)
    }
}

/// Terminal panic sequence reporting `PanicInfo` through a [`Console`] before parking [`Machine`].
pub struct PanicHalt<'a, C, M> {
    info: &'a PanicInfo<'a>,
    console: C,
    machine: M,
}

impl<'a, C, M> PanicHalt<'a, C, M> {
    /// Binds a panic record to its target console and machine substrate.
    pub const fn new(info: &'a PanicInfo<'a>, console: C, machine: M) -> Self {
        Self {
            info,
            console,
            machine,
        }
    }
}

impl<C: Console, M: Machine> PanicHalt<'_, C, M> {
    /// Emits the formatted panic diagnostics and parks the CPU indefinitely.
    pub fn halt(mut self) -> ! {
        Scribe::new(&mut self.console).println("");
        Scribe::new(TaggedConsole::new(&mut self.console, "[PANIC] "))
            .inscribe_line(format_args!("{}", self.info));

        loop {
            self.machine.relax();
        }
    }
}
