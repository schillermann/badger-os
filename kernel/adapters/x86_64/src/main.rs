//! Standalone bare-metal `x86_64-unknown-none` binary entry point for `adapter-x86_64`.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use adapter_x86_64::{badger_uefi_entry, report_panic, CpuHalt};
use badger_x86_64::UefiBoot;

/// Bare-metal x86_64 entry point invoked when booted without an external `UefiBoot` pointer.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let fallback = UefiBoot::new(0, None);
    badger_uefi_entry(&fallback)
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    report_panic(info);
    CpuHalt::new().forever()
}
