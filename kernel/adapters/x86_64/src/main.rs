//! Bare-metal `x86_64` Long-Mode hardware adapter for Badger OS (`UEFI` / `QEMU q35` / `VirtualBox`).
//!
//! Enforces ADR-005 mutually exclusive boot profiles (`profile-desktop` vs. `profile-headless`)
//! and delegates all policy, memory ownership, capability, and scheduling logic to unmodified
//! `badger-core` through `badger-x86_64`.

#![no_std]
#![no_main]

#[cfg(all(feature = "profile-desktop", feature = "profile-headless"))]
compile_error!(
    "ADR-005: `profile-desktop` and `profile-headless` are mutually exclusive device profiles."
);

#[cfg(not(any(feature = "profile-desktop", feature = "profile-headless")))]
compile_error!(
    "ADR-005: enable exactly one of `profile-desktop` or `profile-headless` on `adapter-x86_64`."
);

use core::arch::asm;
use core::panic::PanicInfo;

use badger_core::{
    AsidCompensatedPlatform, Console, CounterFrequency, HardwareSubstrate, Kernel, Microkernel,
    Scribe,
};
use badger_x86_64::{
    ApicIrqChip, ApicTimer, AuditedX86Platform, BoundedPortBus, BusFault, Com1Serial,
    CountedIrqChip, CrlfConsole, FkMmioBus, FkTlbFence, FkTsc, IommuEnforcedPlatform, IommuVendor,
    MonotonicTsc, PortBus, PrefixedConsole, RingTrapQueue, SafeApicIrqChip, SafeX86Mmu,
    VendorTaggedIommu, X86ContextBank, X86CpuControl, X86Iommu, X86Mmu, X86PageTable, X86_64Cpu,
    X86_64Platform, COM1_BASE_PORT, COM1_PORT_SPAN,
};

/// Live x86_64 `in`/`out` I/O port bus adapter confined by `BoundedPortBus`.
struct HardwarePortBus;

impl PortBus for HardwarePortBus {
    fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
        let value: u8;
        // SAFETY: Port access is bounded by `BoundedPortBus` to COM1 (`0x3F8..0x400`).
        unsafe {
            asm!("in al, dx", out("al") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
        // SAFETY: Port access is bounded by `BoundedPortBus` to COM1 (`0x3F8..0x400`).
        unsafe {
            asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }

    fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
        let value: u32;
        // SAFETY: Port access is bounded by `BoundedPortBus`.
        unsafe {
            asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags));
        }
        Ok(value)
    }

    fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
        // SAFETY: Port access is bounded by `BoundedPortBus`.
        unsafe {
            asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
        }
        Ok(())
    }
}

/// Live x86_64 Ring-0 CPU control (`sti; nop; cli` and `hlt`).
struct HardwareX86CpuControl;

impl X86CpuControl for HardwareX86CpuControl {
    fn pulse_irq_window(&mut self) {
        // SAFETY: Ring-0 interrupt window pulse matching `badger-core` event-loop discipline.
        unsafe {
            asm!("sti", "nop", "cli", options(nomem, nostack));
        }
    }

    fn halt(&mut self) {
        // SAFETY: Ring-0 low-power halt until next interrupt.
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
    }
}

/// Bare-metal x86_64 entry point invoked by the UEFI bootloader (`EFI/BOOT/BOOTX64.EFI`).
#[no_mangle]
pub extern "C" fn _start() -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.initialize();

    let mut console = PrefixedConsole::new(CrlfConsole::new(com1), b"[badger-x86_64] ");
    Scribe::new(&mut console).println("Booting Badger OS x86_64 Long-Mode adapter...");

    let mut page_table_pool = [X86PageTable::empty(); 16];
    let mmu = SafeX86Mmu::new(X86Mmu::<FkTlbFence, 8>::new(
        FkTlbFence::new(),
        0x0010_0000,
        &mut page_table_pool,
    ));
    let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(ApicIrqChip::new(
        FkMmioBus::<256>::new(),
        FkMmioBus::<64>::new(),
    )));
    let freq = CounterFrequency::new(1_000_000).expect("non-zero frequency");
    let timer = ApicTimer::new(
        FkMmioBus::<256>::new(),
        MonotonicTsc::new(FkTsc::new(0), 0),
        freq,
        0,
    );
    let contexts = X86ContextBank::<16>::new();
    let substrate = HardwareSubstrate::with_contexts(mmu, irq_chip, timer, contexts);
    let iommu = VendorTaggedIommu::new(X86Iommu::<64>::new(), IommuVendor::IntelVtd);
    let cpu = X86_64Cpu::classic_pc_vtd(HardwareX86CpuControl);

    let platform =
        AsidCompensatedPlatform::new(AuditedX86Platform::new(IommuEnforcedPlatform::new(
            X86_64Platform::new(cpu, RingTrapQueue::<32>::new(), substrate, iommu),
        )));

    let kernel = Microkernel::new(platform);
    let _live = kernel.boot(&mut console);

    loop {
        // SAFETY: Halt permanently once kernel returns.
        unsafe {
            asm!("cli", "hlt", options(nomem, nostack));
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    let mut com1 = Com1Serial::new(BoundedPortBus::new(
        HardwarePortBus,
        COM1_BASE_PORT,
        COM1_PORT_SPAN,
    ));
    com1.put(b'!');
    loop {
        // SAFETY: Halt CPU on unrecoverable kernel panic.
        unsafe {
            asm!("cli", "hlt", options(nomem, nostack));
        }
    }
}
