#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

#[cfg(all(feature = "profile-desktop", feature = "profile-headless"))]
compile_error!(
    "ADR-005: `profile-desktop` and `profile-headless` are mutually exclusive; select exactly one device profile"
);

#[cfg(not(any(feature = "profile-desktop", feature = "profile-headless")))]
compile_error!("ADR-005: select one device profile (`profile-desktop` or `profile-headless`)");

mod boot;
mod context;
mod cpu;
#[cfg(feature = "profile-desktop")]
mod desktop;
mod fdt;
mod gic;
mod init;
#[cfg(feature = "profile-desktop")]
mod library;
mod mmio;
mod mmu;
mod pl011;
mod platform;
mod pte;
#[cfg(feature = "profile-headless")]
mod shell;
mod smmu;
mod syndrome;
mod timer;
mod user_driver;
mod user_ipc;
mod vectors;
mod virtio;

use core::arch::global_asm;
use core::panic::PanicInfo;

#[cfg(feature = "profile-desktop")]
use badger_core::{
    AvailableMachinePower, MachinePower, PowerFault, PowerTransition, PsciConduit,
    TracedMachinePower,
};
use badger_core::{
    BannerKernel, BootedKernel, Console, EternalSystem, IdleLiveKernel, Kernel, LiveKernel,
    TimerQuantum,
};

use crate::boot::{
    Aarch64BootKernel, Aarch64HardwareKernel, ExecutionStage, InterruptStage, LiveInterrupts,
    PanicHalt, VerifiedEl0, VerifiedGic, VerifiedIpc, VerifiedMmu, VerifiedTimer, VerifiedVectors,
};
use crate::context::{El0Blueprint, LiveEl0Bank, UnarmedEl0Bank};
use crate::cpu::Aarch64Cpu;
#[cfg(feature = "profile-desktop")]
use crate::cpu::PsciMachinePower;
#[cfg(feature = "profile-desktop")]
use crate::desktop::VerifiedDesktop;
use crate::fdt::{BootFdt, PanicUartSlot, UartDevice};
use crate::gic::UnarmedGicV2;
use crate::init::VerifiedInit;
#[cfg(feature = "profile-desktop")]
use crate::mmio::MmioRegion;
use crate::mmu::{LiveAarch64Mmu, MappedApertureMmu, UnarmedMmu};
use crate::pl011::VirtConsole;
#[cfg(feature = "profile-headless")]
use crate::shell::ShellKernel;
use crate::smmu::VerifiedSmmu;
use crate::timer::UnarmedGenericTimer;
use crate::user_driver::VerifiedUserImage;
use crate::user_ipc::VerifiedUserIpc;
use crate::vectors::{LiveTrapChannel, UnarmedVectors};
use crate::virtio::VerifiedVirtio;

/// Zero-overhead adapter bridging an already-initialized [`LiveEl0Bank`] into the next
/// [`El0Blueprint`] verification stage so `EL0` self-tests compose flat (`R15`).
struct ReadyEl0Bank {
    bank: LiveEl0Bank,
}

impl ReadyEl0Bank {
    const fn new(bank: LiveEl0Bank) -> Self {
        Self { bank }
    }
}

impl El0Blueprint for ReadyEl0Bank {
    fn initialize(
        self,
        _console: &mut dyn Console,
        _cpu: Aarch64Cpu,
        _mmu: &mut LiveAarch64Mmu,
        _interrupts: &mut LiveInterrupts,
        _traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        self.bank
    }
}

/// Composed `EL0` verification pipeline executing preemption, IPC, two-process Rust RPC,
/// and `EL0` PL011 driver self-tests sequentially with generic depth `<= 2` (`R15`).
struct VerifiedUserSpace {
    uart: UartDevice,
}

impl VerifiedUserSpace {
    const fn new(uart: UartDevice) -> Self {
        Self { uart }
    }
}

impl El0Blueprint for VerifiedUserSpace {
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        let bank = VerifiedIpc::new(VerifiedEl0::new(UnarmedEl0Bank::new()))
            .initialize(console, cpu, mmu, interrupts, traps);
        let bank = VerifiedUserIpc::new(ReadyEl0Bank::new(bank))
            .initialize(console, cpu, mmu, interrupts, traps);
        VerifiedUserImage::new(self.uart, ReadyEl0Bank::new(bank))
            .initialize(console, cpu, mmu, interrupts, traps)
    }
}

/// Named envelope encapsulating traced PSCI machine power control (`R15`).
#[cfg(feature = "profile-desktop")]
struct DesktopMachinePower {
    inner: TracedMachinePower<AvailableMachinePower<PsciMachinePower>, VirtConsole>,
}

#[cfg(feature = "profile-desktop")]
impl DesktopMachinePower {
    const fn from_inner(
        inner: TracedMachinePower<AvailableMachinePower<PsciMachinePower>, VirtConsole>,
    ) -> Self {
        Self { inner }
    }

    fn new(psci_conduit: Option<PsciConduit>, uart_region: MmioRegion) -> Self {
        let psci = psci_conduit.map(|conduit| PsciMachinePower::new(Aarch64Cpu::new(), conduit));
        Self::from_inner(TracedMachinePower::new(
            AvailableMachinePower::new(psci),
            VirtConsole::new(uart_region),
        ))
    }
}

#[cfg(feature = "profile-desktop")]
impl MachinePower for DesktopMachinePower {
    fn transition(&mut self, request: PowerTransition) -> Result<(), PowerFault> {
        self.inner.transition(request)
    }
}

/// Steady-state 100 Hz (`10 ms`) hardware timer tick quantum driving kernel timekeeping.
const KERNEL_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(10) {
    Some(q) => q,
    None => unreachable!(),
};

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
    // Standard 64-byte ARM64 Linux Kernel Image header (QEMU virt, U-Boot, Raspberry Pi):
    // Causes QEMU / firmware to load this image at RAM_BASE + 0x80000 and pass DTB in x0.
    b       .Lboot_entry             // 0x00: code0
    .word   0                        // 0x04: code1
    .quad   0x00080000               // 0x08: text_offset (512 KiB)
    .quad   __image_size             // 0x10: image_size (covers .bss, stack & PT arena)
    .quad   0x000000000000000a       // 0x18: flags (LE, 4 KiB pages, phys placement)
    .quad   0                        // 0x20: res2
    .quad   0                        // 0x28: res3
    .quad   0                        // 0x30: res4
    .ascii  "ARM\x64"                // 0x38: magic ("ARM\x64")
    .word   0                        // 0x3c: res5

.Lboot_entry:
    // Preserve incoming boot DTB physical pointer (x0) in callee-saved x19 across EL2 -> EL1
    mov     x19, x0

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
    // Pass preserved boot DTB physical address in x0 and jump into higher-half TTBR1_EL1 Rust kernel
    mov     x0, x19
    ldr     x8, =kernel_main
    br      x8

.Lpark_core:
    wfe
    b       .Lpark_core

    .ltorg
"#
);

#[no_mangle]
pub extern "C" fn kernel_main(dtb_phys: u64) -> ! {
    let board = BootFdt::new(dtb_phys)
        .discover()
        .expect("failed to parse boot Flattened DeviceTree");
    let uart_region = board.uart().higher_half();
    let gicd_region = board.gic().dist_region();
    let gicc_region = board.gic().cpu_if_region();
    let virtio_bus = board.virtio();
    #[cfg(feature = "profile-desktop")]
    let psci_conduit = board.psci_conduit();

    let inventory = *board.inventory();
    let uart_device = board.uart();
    let mut console = VirtConsole::new(uart_region);

    #[cfg(feature = "profile-desktop")]
    const PROFILE_BANNER: &str = "Badger OS - AArch64 Desktop Profile";
    #[cfg(feature = "profile-headless")]
    const PROFILE_BANNER: &str = "Badger OS - AArch64 Headless Profile";

    // Stage 1: Banner + pre-boot init & SMMU verification (depth <= 3, flat across `BootedKernel`).
    let _ = BannerKernel::new(
        PROFILE_BANNER,
        VerifiedInit::new(inventory, BootedKernel::new(IdleLiveKernel::new())),
    )
    .boot(&mut console);
    let _ = VerifiedSmmu::new(BootedKernel::new(IdleLiveKernel::new())).boot(&mut console);

    // Stage 2: Hardware microkernel bootstrap.
    let mmu_stage = VerifiedMmu::new(MappedApertureMmu::new(
        virtio_bus.higher_half(),
        UnarmedMmu::new(uart_region, gicd_region, gicc_region),
    ));
    let irq_stage = InterruptStage::new(
        VerifiedGic::new(UnarmedGicV2::new(gicd_region, gicc_region)),
        VerifiedTimer::new(UnarmedGenericTimer::with_ppi(board.timer_ppi())),
        KERNEL_TICK_QUANTUM,
    );
    let exec_stage = ExecutionStage::new(Aarch64Cpu::new(), VerifiedUserSpace::new(uart_device));
    let hw_kernel = Aarch64HardwareKernel::new(
        VerifiedVectors::new(UnarmedVectors::new()),
        mmu_stage,
        irq_stage,
        exec_stage,
    );
    let mut core_live = Aarch64BootKernel::new(board, hw_kernel).boot(&mut console);

    // Stage 3: Post-MMU VirtIO self-test + active profile runtime over `&mut dyn LiveKernel`.
    let mut virtio_live = VerifiedVirtio::new(
        virtio_bus,
        BootedKernel::new(&mut core_live as &mut dyn LiveKernel),
    )
    .boot(&mut console);

    #[cfg(feature = "profile-desktop")]
    {
        let power = DesktopMachinePower::new(psci_conduit, uart_region);
        let mut desktop_live = VerifiedDesktop::new(
            virtio_bus,
            gicd_region,
            power,
            BootedKernel::new(&mut virtio_live as &mut dyn LiveKernel),
        )
        .boot(&mut console);
        EternalSystem::new(
            BootedKernel::new(&mut desktop_live as &mut dyn LiveKernel),
            console,
        )
        .run();
    }

    #[cfg(feature = "profile-headless")]
    {
        let mut shell_live = ShellKernel::new(
            uart_region,
            BootedKernel::new(&mut virtio_live as &mut dyn LiveKernel),
        )
        .boot(&mut console);
        EternalSystem::new(
            BootedKernel::new(&mut shell_live as &mut dyn LiveKernel),
            console,
        )
        .run()
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    PanicHalt::new(
        info,
        VirtConsole::new(PanicUartSlot::new().current()),
        Aarch64Cpu::new(),
    )
    .halt()
}
