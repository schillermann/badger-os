//! Dedicated `x86_64-unknown-uefi` PE32+ bootloader stub (`EFI/BOOT/BOOTX64.EFI`) for Badger OS.
//!
//! Encapsulates the raw UEFI `EFI_SYSTEM_TABLE` behind `badger_x86_64::UefiFirmware`, composes
//! the `Elegant Objects` decorator stack (`NativeResolutionGop`, `ValidatedAcpiHandoff`,
//! `AuditedUefiBoot`), executes `ExitBootServices` (with stale-`MapKey` retry) via
//! `badger_x86_64::UefiBootStage`, and hands off the immutable `UefiBoot` directly to
//! `adapter_x86_64::badger_uefi_entry` under ADR-005 profile isolation.

#![no_std]
#![no_main]

#[cfg(all(feature = "profile-desktop", feature = "profile-headless"))]
compile_error!(
    "ADR-005: `profile-desktop` and `profile-headless` are mutually exclusive device profiles."
);

#[cfg(not(any(feature = "profile-desktop", feature = "profile-headless")))]
compile_error!(
    "ADR-005: enable exactly one of `profile-desktop` or `profile-headless` on `boot-uefi-x86_64`."
);

mod ffi;

use core::panic::PanicInfo;

use adapter_x86_64::{badger_uefi_entry, CpuHalt, HardwarePortBus};
use badger_core::Console;
use badger_x86_64::{
    AuditedUefiBoot, BoundedAcpiMemory, BoundedPortBus, Com1Serial, UefiBoot, UefiBootSequence,
    UefiBootStage, UefiFirmware, ValidatedAcpiHandoff, COM1_BASE_PORT, COM1_PORT_SPAN,
};

use ffi::{EfiSystemTable, IdentityAcpiMemory, RawUefiFirmware, EFI_LOAD_ERROR};

/// Upper physical address bound for identity-mapped pre-kernel ACPI RSDP validation (4 GiB).
const ACPI_IDENTITY_LIMIT: u64 = 0x0001_0000_0000;

/// Encapsulated UEFI PE32+ boot orchestrator wiring `RawUefiFirmware` into `badger-x86_64`.
struct UefiStubEntry {
    image_handle: usize,
    system_table: *mut EfiSystemTable,
}

impl UefiStubEntry {
    const fn new(image_handle: usize, system_table: *mut EfiSystemTable) -> Self {
        Self {
            image_handle,
            system_table,
        }
    }

    fn launch(self) -> usize {
        let mut raw_fw = RawUefiFirmware::new(self.image_handle, self.system_table);
        let bounded_acpi =
            BoundedAcpiMemory::new(IdentityAcpiMemory::new(), 0x1000, ACPI_IDENTITY_LIMIT);

        #[cfg(feature = "profile-desktop")]
        let handoff: Result<UefiBoot, _> = {
            use badger_x86_64::NativeResolutionGop;
            let mut gop_fw = NativeResolutionGop::new(&mut raw_fw as &mut dyn UefiFirmware);
            let mut acpi_fw =
                ValidatedAcpiHandoff::new(&mut gop_fw as &mut dyn UefiFirmware, bounded_acpi);
            let mut audited = AuditedUefiBoot::<_, 16>::new(&mut acpi_fw as &mut dyn UefiFirmware);
            UefiBootStage::desktop(&mut audited as &mut dyn UefiFirmware).prepare_handoff()
        };

        #[cfg(feature = "profile-headless")]
        let handoff: Result<UefiBoot, _> = {
            let mut acpi_fw =
                ValidatedAcpiHandoff::new(&mut raw_fw as &mut dyn UefiFirmware, bounded_acpi);
            let mut audited = AuditedUefiBoot::<_, 16>::new(&mut acpi_fw as &mut dyn UefiFirmware);
            UefiBootStage::headless(&mut audited as &mut dyn UefiFirmware).prepare_handoff()
        };

        match handoff {
            Ok(boot_info) => badger_uefi_entry(&boot_info),
            Err(_) => EFI_LOAD_ERROR,
        }
    }
}

/// UEFI PE32+ application entry point (`EFI/BOOT/BOOTX64.EFI`).
#[no_mangle]
pub extern "efiapi" fn efi_main(image_handle: usize, system_table: *mut EfiSystemTable) -> usize {
    UefiStubEntry::new(image_handle, system_table).launch()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();
    com1.put(b'!');
    CpuHalt::new().forever()
}
