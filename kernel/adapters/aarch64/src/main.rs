#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

mod boot;
mod cpu;
mod gic;
mod mmio;
mod pl011;
mod platform;
mod syndrome;
mod vectors;

use core::arch::global_asm;
use core::panic::PanicInfo;

use badger_core::{BannerKernel, EternalSystem};

use crate::boot::{
    Aarch64BootKernel, Aarch64HardwareKernel, PanicHalt, VerifiedGic, VerifiedVectors,
};
use crate::cpu::Aarch64Cpu;
use crate::gic::UnarmedGicV2;
use crate::mmio::MmioRegion;
use crate::pl011::VirtConsole;
use crate::vectors::UnarmedVectors;

/// 4 KiB PL011 UART MMIO aperture on the QEMU `virt` machine (`0x0900_0000..0x0900_1000`).
const UART0_REGION: MmioRegion = MmioRegion::new(0x0900_0000, 0x1000);
/// 64 KiB GICv2 Distributor (`GICD`) MMIO aperture on QEMU `virt` (`0x0800_0000..0x0801_0000`).
const GICD_REGION: MmioRegion = MmioRegion::new(0x0800_0000, 0x10000);
/// 64 KiB GICv2 CPU Interface (`GICC`) MMIO aperture on QEMU `virt` (`0x0801_0000..0x0802_0000`).
const GICC_REGION: MmioRegion = MmioRegion::new(0x0801_0000, 0x10000);

// Minimal AArch64 boot stub:
// 1. Park all secondary CPU cores across Aff3:Aff2:Aff1:Aff0 (only 0.0.0.0 proceeds).
// 2. If entered at EL2 (hypervisor), configure EL2 controls and drop via `eret` to EL1h.
// 3. Enable FP/SIMD (`CPACR_EL1.FPEN = 0b11`) so compiler-emitted NEON instructions never trap.
// 4. Set the stack pointer to `__stack_top`, zero `.bss`, and jump to `kernel_main`.
global_asm!(
    r#"
    .section .text._start
    .global _start
    .type _start, @function
_start:
    // Read MPIDR_EL1 and test full affinity mask Aff3[39:32] | Aff2:Aff1:Aff0[23:0]
    mrs     x0, mpidr_el1
    ldr     x1, =0x000000ff00ffffff
    tst     x0, x1
    b.ne    .Lpark_core

    // Inspect CurrentEL; if booted in EL2, descend cleanly into EL1h
    mrs     x0, CurrentEL
    lsr     x0, x0, #2
    cmp     x0, #2
    b.ne    .Lat_el1

    // Grant EL1 access to physical counter & timer; zero virtual counter offset
    mrs     x0, cnthctl_el2
    orr     x0, x0, #0x3
    msr     cnthctl_el2, x0
    msr     cntvoff_el2, xzr

    // Disable EL2 coprocessor/SIMD traps (TFP = 0, preserve RES1 bits 0x33ff)
    mov     x0, #0x33ff
    msr     cptr_el2, x0

    // Set EL1 execution state to AArch64 (HCR_EL2.RW = bit 31)
    mov     x0, #(1 << 31)
    msr     hcr_el2, x0

    // Prepare SPSR_EL2 (DAIF masked | EL1h = 0x3c5) and ELR_EL2, then eret
    mov     x0, #0x3c5
    msr     spsr_el2, x0
    adr     x0, .Lat_el1
    msr     elr_el2, x0
    eret

.Lat_el1:
    // Mask DAIF in direct-EL1 entry so IRQ delivery stays gated until VBAR_EL1 & GIC are ready
    msr     daifset, #0xf

    // Enable FP/SIMD in EL1 & EL0 (CPACR_EL1.FPEN = 0b11, bits [21:20])
    mov     x0, #(3 << 20)
    msr     cpacr_el1, x0
    isb

    // Set up stack pointer
    ldr     x0, =__stack_top
    mov     sp, x0

    // Clear .bss section
    ldr     x0, =__bss_start
    ldr     x1, =__bss_end
.Lbss_loop:
    cmp     x0, x1
    b.hs    .Lbss_done
    str     xzr, [x0], #8
    b       .Lbss_loop

.Lbss_done:
    bl      kernel_main

.Lpark_core:
    wfe
    b       .Lpark_core
"#
);

#[no_mangle]
pub extern "C" fn kernel_main() -> ! {
    EternalSystem::new(
        BannerKernel::new(
            "Badger OS - AArch64 Microkernel",
            Aarch64BootKernel::new(
                UART0_REGION,
                Aarch64HardwareKernel::new(
                    VerifiedVectors::new(UnarmedVectors::new()),
                    VerifiedGic::new(UnarmedGicV2::new(GICD_REGION, GICC_REGION)),
                    Aarch64Cpu::new(),
                ),
            ),
        ),
        VirtConsole::new(UART0_REGION),
    )
    .run()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    PanicHalt::new(info, VirtConsole::new(UART0_REGION), Aarch64Cpu::new()).halt()
}
