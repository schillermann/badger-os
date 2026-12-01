#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

mod boot;
mod context;
mod cpu;
mod gic;
mod mmio;
mod mmu;
mod pl011;
mod platform;
mod pte;
mod syndrome;
mod timer;
mod user_driver;
mod user_ipc;
mod vectors;

use core::arch::global_asm;
use core::panic::PanicInfo;

use badger_core::{BannerKernel, EternalSystem, TimerQuantum};

use crate::boot::{
    Aarch64BootKernel, Aarch64HardwareKernel, ExecutionStage, InterruptStage, PanicHalt,
    VerifiedEl0, VerifiedGic, VerifiedIpc, VerifiedMmu, VerifiedTimer, VerifiedVectors,
};
use crate::context::UnarmedEl0Bank;
use crate::cpu::Aarch64Cpu;
use crate::gic::UnarmedGicV2;
use crate::mmio::MmioRegion;
use crate::mmu::UnarmedMmu;
use crate::pl011::VirtConsole;
use crate::timer::UnarmedGenericTimer;
use crate::user_driver::VerifiedUserDriver;
use crate::user_ipc::VerifiedUserIpc;
use crate::vectors::UnarmedVectors;

/// Higher-half `TTBR1_EL1` offset (`0xFFFF_0000_0000_0000`) applied to `EL1` MMIO & kernel sections.
const KERNEL_MMIO_OFFSET: usize = 0xffff_0000_0000_0000;

/// Steady-state 100 Hz (`10 ms`) hardware timer tick quantum driving kernel timekeeping.
const KERNEL_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(10) {
    Some(q) => q,
    None => unreachable!(),
};

/// 4 KiB PL011 UART MMIO aperture in higher-half `TTBR1_EL1` space (`0xFFFF_0000_0900_0000`).
const UART0_REGION: MmioRegion = MmioRegion::new(KERNEL_MMIO_OFFSET + 0x0900_0000, 0x1000);
/// 64 KiB GICv2 Distributor (`GICD`) aperture in higher-half `TTBR1_EL1` (`0xFFFF_0000_0800_0000`).
const GICD_REGION: MmioRegion = MmioRegion::new(KERNEL_MMIO_OFFSET + 0x0800_0000, 0x10000);
/// 64 KiB GICv2 CPU Interface (`GICC`) aperture in higher-half `TTBR1_EL1` (`0xFFFF_0000_0801_0000`).
const GICC_REGION: MmioRegion = MmioRegion::new(KERNEL_MMIO_OFFSET + 0x0801_0000, 0x10000);

// Minimal AArch64 physical-to-higher-half boot stub:
// 1. Park secondary CPU cores across Aff3:Aff2:Aff1:Aff0 (only 0.0.0.0 proceeds).
// 2. If entered at EL2, configure EL2 controls and drop cleanly via `eret` to EL1h.
// 3. Enable FP/SIMD (`CPACR_EL1.FPEN = 0b11`) so compiler-emitted NEON instructions never trap.
// 4. Populate 8 KiB bootstrap L0/L1 page tables (`__boot_l0` / `__boot_l1`), enable MMU + caches
//    with `TTBR0_EL1` (temporary identity) + `TTBR1_EL1` (higher-half `0xFFFF_0000_...`).
// 5. Switch `SP` to higher-half `__stack_top`, zero higher-half `.bss`, and branch to `kernel_main`
//    (where `UnarmedMmu` replaces the bootstrap mapping with 4-level 4 KiB `W^X` page tables).
global_asm!(
    r#"
    .section .text._start, "ax"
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

    // Zero 8 KiB physical bootstrap page tables [__boot_pt_start, __boot_pt_end)
    ldr     x0, =__boot_pt_start
    ldr     x1, =__boot_pt_end
.Lboot_pt_zero:
    cmp     x0, x1
    b.hs    .Lboot_pt_ready
    str     xzr, [x0], #8
    b       .Lboot_pt_zero

.Lboot_pt_ready:
    // Link __boot_l0[0] -> __boot_l1 | VALID | TABLE (0x3)
    ldr     x0, =__boot_l0
    ldr     x1, =__boot_l1
    orr     x2, x1, #0x3
    str     x2, [x0, #0]

    // __boot_l1[0]: 0x0000_0000..0x4000_0000 -> 1 GiB Device-nGnRnE (AttrIndx=1, AF=1, PXN=1, UXN=1)
    ldr     x2, =0x0060000000000405
    str     x2, [x1, #0]

    // __boot_l1[1]: 0x4000_0000..0x8000_0000 -> 1 GiB Normal WBWA (AttrIndx=0, SH=Inner, AF=1, UXN=1)
    ldr     x2, =0x0040000040000701
    str     x2, [x1, #8]

    // Program MAIR_EL1 (Attr0 = 0xff Normal WBWA, Attr1 = 0x00 Device-nGnRnE)
    mov     x2, #0xff
    msr     mair_el1, x2

    // Program TCR_EL1 (T0SZ=16, T1SZ=16, 4KiB TG0/TG1, WBWA Inner-Shareable + dynamic IPS)
    mrs     x3, id_aa64mmfr0_el1
    and     x3, x3, #0x7
    mov     x4, #5
    cmp     x3, x4
    csel    x3, x3, x4, ls
    lsl     x3, x3, #32
    ldr     x2, =0xb5103510
    orr     x2, x2, x3
    msr     tcr_el1, x2

    // Install __boot_l0 in both TTBR0_EL1 (identity jump) and TTBR1_EL1 (higher-half kernel)
    msr     ttbr0_el1, x0
    msr     ttbr1_el1, x0
    dsb     ish
    isb
    tlbi    vmalle1
    dsb     ish
    isb

    // Enable MMU (M, bit 0), D-cache (C, bit 2), SP alignment (SA/SA0, bits 3..4), I-cache (I, bit 12)
    mrs     x2, sctlr_el1
    ldr     x3, =0x03080002
    bic     x2, x2, x3
    ldr     x3, =0x0000101d
    orr     x2, x2, x3
    msr     sctlr_el1, x2
    isb

    // Switch stack pointer to higher-half __stack_top
    ldr     x0, =__stack_top
    mov     sp, x0

    // Zero higher-half .bss section
    ldr     x0, =__bss_start
    ldr     x1, =__bss_end
.Lbss_loop:
    cmp     x0, x1
    b.hs    .Lbss_done
    str     xzr, [x0], #8
    b       .Lbss_loop

.Lbss_done:
    // Jump via absolute 64-bit address into higher-half TTBR1_EL1 Rust kernel
    ldr     x8, =kernel_main
    br      x8

.Lpark_core:
    wfe
    b       .Lpark_core

    .ltorg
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
                    VerifiedMmu::new(UnarmedMmu::new(UART0_REGION, GICD_REGION, GICC_REGION)),
                    InterruptStage::new(
                        VerifiedGic::new(UnarmedGicV2::new(GICD_REGION, GICC_REGION)),
                        VerifiedTimer::new(UnarmedGenericTimer::new()),
                        KERNEL_TICK_QUANTUM,
                    ),
                    ExecutionStage::new(
                        Aarch64Cpu::new(),
                        VerifiedUserDriver::new(VerifiedUserIpc::new(VerifiedIpc::new(
                            VerifiedEl0::new(UnarmedEl0Bank::new()),
                        ))),
                    ),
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
