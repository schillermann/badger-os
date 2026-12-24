//! Dedicated `x86_64` Limine Boot Protocol higher-half boot shim (`boot/limine-x86_64`)
//! for Badger OS on Legacy BIOS and hybrid UEFI PCs (including the Asus Eee PC 1015PX).
//!
//! Translates Limine protocol responses (HHDM, ACPI RSDP, physical memory map, and
//! `profile-desktop` linear framebuffer) through `#![forbid(unsafe_code)]`
//! `badger_x86_64::LimineBootSnapshot` into `adapter_x86_64::badger_x86_entry`, preserving
//! strict ADR-005 profile isolation (`profile-desktop` vs. `profile-headless`).

#![no_std]
#![no_main]

#[cfg(all(feature = "profile-desktop", feature = "profile-headless"))]
compile_error!(
    "ADR-005: `profile-desktop` and `profile-headless` are mutually exclusive device profiles."
);

#[cfg(not(any(feature = "profile-desktop", feature = "profile-headless")))]
compile_error!(
    "ADR-005: enable exactly one of `profile-desktop` or `profile-headless` on `boot-limine-x86_64`."
);

mod ffi;

use core::panic::PanicInfo;

use adapter_x86_64::{badger_x86_entry, report_panic, CpuHalt, HardwarePortBus};
use badger_core::Scribe;
use badger_x86_64::{
    BoundedPortBus, Com1Serial, CrlfConsole, LimineBootFault, COM1_BASE_PORT, COM1_PORT_SPAN,
};

use ffi::LimineBootReader;

/// Encapsulated Limine boot orchestrator handing off into `adapter_x86_64::badger_x86_entry`.
struct LimineStubEntry;

impl LimineStubEntry {
    const fn new() -> Self {
        Self
    }

    fn launch(self) -> ! {
        let handoff = LimineBootReader::new().read_snapshot().and_then(|snap| {
            #[cfg(feature = "profile-desktop")]
            {
                snap.into_desktop_handoff()
            }
            #[cfg(feature = "profile-headless")]
            {
                snap.into_headless_handoff()
            }
        });

        match handoff {
            Ok((boot_info, phys_offset)) => badger_x86_entry(&boot_info, phys_offset),
            Err(fault) => Self::halt_on_fault(fault),
        }
    }

    fn halt_on_fault(fault: LimineBootFault) -> ! {
        let mut com1 = Com1Serial::new(BoundedPortBus::new(
            HardwarePortBus,
            COM1_BASE_PORT,
            COM1_PORT_SPAN,
        ));
        com1.initialize();
        let mut serial = CrlfConsole::new(com1);
        Scribe::new(&mut serial)
            .inscribe_line(format_args!("[PANIC] Limine handoff failed: {fault}"));
        CpuHalt::new().forever()
    }
}

/// Higher-half `x86_64` ELF64 entry point invoked by the Limine bootloader.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    LimineStubEntry::new().launch()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    report_panic(info);
    CpuHalt::new().forever()
}
