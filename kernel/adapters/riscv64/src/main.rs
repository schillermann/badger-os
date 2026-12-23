#![no_std]
#![no_main]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

mod csr;
mod trap_vec;

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::fmt::Write;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

use badger_core::{
    BannerKernel, Console, DomainId, EternalSystem, HardwareSubstrate, IrqChip, Kernel,
    KernelIntent, Microkernel, Mmu, PageAccess, PageMapping, Platform, PlatformFault, Scribe,
    Timer, TimerQuantum, VirtualPage,
};
use badger_riscv64::{
    AuditedPlatform, CanonicalContextBank, CountedConsole, CountedMmu, CountedPlic, CrlfConsole,
    MonotonicTimebase, Ns16550Uart, PlicChip, PrefixedConsole, RingTrapQueue, Riscv64Cpu,
    Riscv64Platform, RiscvContextBank, RiscvTimer, RiscvVirtBoard, SafeSv39Mmu, Sv39Mmu,
    KERNEL_HIGHER_HALF_OFFSET, VIRT_PLIC_PHYS, VIRT_UART_PHYS,
};

use crate::csr::{HardwareTlbFence, RawMmioBus, SModeCpuControl, SbiTimebase};

/// Steady-state 100 Hz (`10 ms`) hardware timer tick quantum driving kernel timekeeping.
const KERNEL_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(10) {
    Some(q) => q,
    None => unreachable!(),
};

// Minimal RISC-V 64 S-mode physical-to-higher-half Sv39 boot stub (OpenSBI payload at 0x8020_0000):
// 1. Park secondary harts (`a0 != 0`); OpenSBI passes `a0 = hartid`, `a1 = dtb_phys`.
// 2. Preserve incoming boot DTB physical pointer (`a1`) in `s0`.
// 3. Zero 4 KiB bootstrap Sv39 root L2 table (`__boot_l2`) and install 1 GiB megapages:
//      - L2[0]   (identity 0x0000_0000..0x4000_0000) -> MMIO (V|R|W|A|D)
//      - L2[2]   (identity 0x8000_0000..0xC000_0000) -> RAM  (V|R|W|X|A|D)
//      - L2[256] (higher   0xFFFF_FFC0_0000_0000)    -> MMIO (V|R|W|A|D)
//      - L2[258] (higher   0xFFFF_FFC0_8000_0000)    -> RAM  (V|R|W|X|A|D)
// 4. Enable Sv39 MMU via `satp` (`MODE = 8`) + `sfence.vma zero, zero`.
// 5. Switch `sp` to higher-half `__stack_top`, zero higher-half `.bss`, and jump to `kernel_main`.
global_asm!(
    r#"
    .section .text._start, "ax"
    .global _start
    .type _start, @function
_start:
    // Park secondary harts (only hart 0 proceeds)
    bnez    a0, .Lpark_hart

    // Preserve incoming OpenSBI DTB physical pointer in callee-saved s0
    mv      s0, a1

    // Mask all supervisor interrupts during early bootstrap
    csrw    sie, zero
    csrw    sstatus, zero

    // Zero 4 KiB physical bootstrap Sv39 L2 table [__boot_pt_start, __boot_pt_end)
    la      t0, __boot_pt_start
    la      t1, __boot_pt_end
.Lboot_pt_zero:
    bgeu    t0, t1, .Lboot_pt_ready
    sd      zero, 0(t0)
    addi    t0, t0, 8
    j       .Lboot_pt_zero

.Lboot_pt_ready:
    la      t0, __boot_l2

    // 1 GiB megapage flags: MMIO = V|R|W|A|D (0xc7), RAM = V|R|W|X|A|D (0xcf)
    // L2[0] -> phys 0x0000_0000 (PPN=0) | 0xc7
    li      t1, 0xc7
    sd      t1, 0(t0)

    // L2[2] -> phys 0x8000_0000 (PPN = 0x80000, shifted << 10 = 0x2000_0000) | 0xcf
    li      t2, 0x200000cf
    sd      t2, 16(t0)

    // L2[256] (offset 256 * 8 = 2048) -> higher-half MMIO 0xFFFF_FFC0_0000_0000
    li      t3, 2048
    add     t4, t0, t3
    sd      t1, 0(t4)

    // L2[258] (offset 258 * 8 = 2064) -> higher-half RAM 0xFFFF_FFC0_8000_0000
    sd      t2, 16(t4)

    // Activate Sv39 MMU: satp = (8 << 60) | (__boot_l2 >> 12)
    srli    t1, t0, 12
    li      t2, 8
    slli    t2, t2, 60
    or      t1, t1, t2
    csrw    satp, t1
    sfence.vma zero, zero

    // Switch stack pointer to higher-half __stack_top (loaded via 64-bit literal pool)
    ld      sp, .Lsym_stack_top

    // Zero higher-half .bss section
    ld      t0, .Lsym_bss_start
    ld      t1, .Lsym_bss_end
.Lbss_loop:
    bgeu    t0, t1, .Lbss_done
    sd      zero, 0(t0)
    addi    t0, t0, 8
    j       .Lbss_loop

.Lbss_done:
    // Pass preserved OpenSBI DTB physical pointer in a0 and jump to higher-half Rust kernel
    mv      a0, s0
    ld      t0, .Lsym_kernel_main
    jr      t0

.Lpark_hart:
    wfi
    j       .Lpark_hart

    .balign 8
.Lsym_stack_top:
    .quad   __stack_top
.Lsym_bss_start:
    .quad   __bss_start
.Lsym_bss_end:
    .quad   __bss_end
.Lsym_kernel_main:
    .quad   kernel_main
"#
);

/// Discovered QEMU `virt` peripheral physical base addresses extracted from OpenSBI's boot FDT.
#[derive(Clone, Copy)]
struct VirtTopology {
    uart_phys: u64,
    plic_phys: u64,
}

impl VirtTopology {
    const fn new(uart_phys: u64, plic_phys: u64) -> Self {
        Self {
            uart_phys,
            plic_phys,
        }
    }

    const fn uart_phys(self) -> u64 {
        self.uart_phys
    }

    const fn plic_phys(self) -> u64 {
        self.plic_phys
    }
}

/// Encapsulated OpenSBI boot Flattened DeviceTree reader.
struct BootFdt {
    dtb_phys: u64,
}

impl BootFdt {
    const fn new(dtb_phys: u64) -> Self {
        Self { dtb_phys }
    }

    fn discover(self) -> VirtTopology {
        if self.dtb_phys == 0 {
            return VirtTopology::new(VIRT_UART_PHYS, VIRT_PLIC_PHYS);
        }
        let dtb_virt = (KERNEL_HIGHER_HALF_OFFSET + self.dtb_phys) as *const u8;
        // SAFETY: OpenSBI passes a valid physical DTB address inside QEMU RAM mapped into the
        // higher-half direct map; `FdtDeviceTree` validates magic and `totalsize` bounds before reading.
        let slice = unsafe { core::slice::from_raw_parts(dtb_virt, 64 * 1024) };
        match RiscvVirtBoard::from_fdt(slice) {
            Ok(board) => VirtTopology::new(board.uart_mmio().base(), board.plic_mmio().base()),
            Err(_) => VirtTopology::new(VIRT_UART_PHYS, VIRT_PLIC_PHYS),
        }
    }
}

/// [`Kernel`] decorator announcing discovered RISC-V `virt` FDT topology and arming the
/// periodic supervisor timer before delegating execution to unmodified [`badger_core::Microkernel`].
struct RiscvBootKernel<P> {
    platform: P,
    topology: VirtTopology,
    dtb_phys: u64,
}

impl<P> RiscvBootKernel<P> {
    const fn new(platform: P, topology: VirtTopology, dtb_phys: u64) -> Self {
        Self {
            platform,
            topology,
            dtb_phys,
        }
    }
}

impl<P: Platform> Kernel for RiscvBootKernel<P> {
    type Live = <Microkernel<P> as Kernel>::Live;

    fn boot(mut self, console: &mut dyn Console) -> Self::Live {
        {
            let mut scribe = Scribe::new(&mut *console);
            let _ = writeln!(
                scribe,
                "[riscv64] QEMU virt FDT={:#x} UART={:#x} PLIC={:#x}",
                self.dtb_phys,
                self.topology.uart_phys(),
                self.topology.plic_phys()
            );
            let _ = self
                .platform
                .apply(KernelIntent::ArmTimer(KERNEL_TICK_QUANTUM));
            scribe
                .println("[riscv64] Handing off to unmodified badger-core Microkernel event loop");
        }
        Microkernel::new(self.platform).boot(console)
    }
}

/// Exclusive linear handle to the statically pinned [`Sv39Mmu`] page-table pool.
struct PinnedMmu {
    inner: &'static mut Sv39Mmu<HardwareTlbFence, 16, 32>,
}

impl Mmu for PinnedMmu {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.inner.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.inner.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.inner.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.inner.flush_tlb()
    }
}

/// Single-claim static storage keeping `Sv39Mmu`'s 128 KiB page-table pool pinned at a permanent
/// 4 KiB-aligned address in `.bss` (never moved on the stack).
struct PinnedMmuPool {
    claimed: AtomicBool,
    mmu: UnsafeCell<Sv39Mmu<HardwareTlbFence, 16, 32>>,
}

// SAFETY: `PinnedMmuPool::claim_once` uses `AtomicBool::swap` so at most one exclusive
// `PinnedMmu` handle can ever be constructed on the single boot hart (hart 0).
unsafe impl Sync for PinnedMmuPool {}

impl PinnedMmuPool {
    const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            mmu: UnsafeCell::new(Sv39Mmu::new(HardwareTlbFence::new(), 0)),
        }
    }

    fn claim_once(&'static self) -> PinnedMmu {
        assert!(
            !self.claimed.swap(true, Ordering::AcqRel),
            "PinnedMmuPool claimed more than once"
        );
        // SAFETY: Atomic `swap` proved exclusive one-time ownership on hart 0.
        let mmu = unsafe { &mut *self.mmu.get() };
        let tables_phys = (mmu.tables_virt_addr() as u64).wrapping_sub(KERNEL_HIGHER_HALF_OFFSET);
        mmu.rebind_pool_phys_base(tables_phys);
        mmu.install_kernel_megapage(256, 0x0000_0000, PageAccess::DeviceMmio);
        mmu.install_kernel_megapage(258, 0x8000_0000, PageAccess::ReadExecute);
        PinnedMmu { inner: mmu }
    }
}

static KERNEL_MMU_POOL: PinnedMmuPool = PinnedMmuPool::new();

#[no_mangle]
pub extern "C" fn kernel_main(dtb_phys: u64) -> ! {
    trap_vec::install_trap_vector();

    let topology = BootFdt::new(dtb_phys).discover();
    let uart_virt = (KERNEL_HIGHER_HALF_OFFSET + topology.uart_phys()) as usize;
    let plic_virt = (KERNEL_HIGHER_HALF_OFFSET + topology.plic_phys()) as usize;

    let mut uart = Ns16550Uart::new(RawMmioBus::new(uart_virt));
    uart.initialize();
    let mut crlf = CrlfConsole::new(&mut uart as &mut dyn Console);
    let mut prefixed = PrefixedConsole::new("[badger] ", &mut crlf as &mut dyn Console);
    let console = CountedConsole::new(&mut prefixed as &mut dyn Console);

    let mut plic = PlicChip::virt_hart0(RawMmioBus::new(plic_virt));
    plic.initialize();
    let mut irq = CountedPlic::new(&mut plic as &mut dyn IrqChip);

    let mut safe_mmu = SafeSv39Mmu::new(KERNEL_MMU_POOL.claim_once(), 15);
    let mut mmu = CountedMmu::new(&mut safe_mmu as &mut dyn Mmu);

    let mut timer = RiscvTimer::virt(MonotonicTimebase::new(SbiTimebase::new()));
    let contexts = CanonicalContextBank::new(RiscvContextBank::<16>::new());
    let substrate = HardwareSubstrate::with_contexts(
        &mut mmu as &mut dyn Mmu,
        &mut irq as &mut dyn IrqChip,
        &mut timer as &mut dyn Timer,
        contexts,
    );

    let mut raw_platform = Riscv64Platform::new(
        Riscv64Cpu::qemu_virt(SModeCpuControl::new()),
        RingTrapQueue::<16>::new(),
        substrate,
    );
    let mut platform = AuditedPlatform::new(&mut raw_platform as &mut dyn Platform);
    let boot = RiscvBootKernel::new(&mut platform as &mut dyn Platform, topology, dtb_phys);
    let banner = BannerKernel::new("Badger OS - RISC-V 64 Microkernel", boot);
    EternalSystem::new(banner, console).run()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let uart_virt = (KERNEL_HIGHER_HALF_OFFSET + VIRT_UART_PHYS) as usize;
    let mut uart = Ns16550Uart::new(RawMmioBus::new(uart_virt));
    let mut console = CrlfConsole::new(&mut uart);
    let mut scribe = Scribe::new(&mut console);
    let _ = writeln!(scribe, "[riscv64][PANIC] {info}");
    SModeCpuControl::new().halt_forever()
}
