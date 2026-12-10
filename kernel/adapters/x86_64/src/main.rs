//! Standalone bare-metal `x86_64-unknown-none` binary entry point for `adapter-x86_64`.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use adapter_x86_64::{badger_uefi_entry, CpuHalt, HardwarePortBus};
use badger_core::Console;
use badger_x86_64::{BoundedPortBus, Com1Serial, UefiBootInfo, COM1_BASE_PORT, COM1_PORT_SPAN};

/// Bare-metal x86_64 entry point invoked when booted without an external `UefiBootInfo` pointer.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let fallback = UefiBootInfo::new(0, None);
    badger_uefi_entry(&fallback)
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.put(b'!');
    CpuHalt::new().forever()
}
