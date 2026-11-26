use core::panic::PanicInfo;

use badger_core::{Console, Kernel, Scribe, TaggedConsole};

use crate::cpu::Aarch64Cpu;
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

/// Terminal panic sequence reporting `PanicInfo` through a [`Console`] before parking [`Aarch64Cpu`].
pub struct PanicHalt<'a, C> {
    info: &'a PanicInfo<'a>,
    console: C,
    cpu: Aarch64Cpu,
}

impl<'a, C> PanicHalt<'a, C> {
    /// Binds a panic record to its target console and processor core.
    pub const fn new(info: &'a PanicInfo<'a>, console: C, cpu: Aarch64Cpu) -> Self {
        Self { info, console, cpu }
    }
}

impl<C: Console> PanicHalt<'_, C> {
    /// Emits the formatted panic diagnostics and parks the CPU indefinitely.
    pub fn halt(mut self) -> ! {
        Scribe::new(&mut self.console).println("");
        Scribe::new(TaggedConsole::new(&mut self.console, "[PANIC] "))
            .inscribe_line(format_args!("{}", self.info));

        loop {
            self.cpu.relax();
        }
    }
}
