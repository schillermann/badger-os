#![forbid(unsafe_code)]

use core::panic::PanicInfo;

use badger_core::{
    AccessAttempt, ActiveMicrokernel, AsidCompensatedPlatform, CapSlot, CapTransfer, Console,
    EventSource, FaultKind, IrqChip, IrqLine, Kernel, KernelEvent, LoggedKernel, Microkernel,
    PageFaultRecord, Scribe, StormGuardedIrqChip, SyscallPayload, TaggedConsole,
};

use crate::cpu::{Aarch64Cpu, El1IrqWindow};
use crate::gic::{GicBlueprint, LiveGicV2, SafeGicV2};
use crate::mmio::MmioRegion;
use crate::platform::Aarch64Platform;
use crate::syndrome::TrapSyndrome;
use crate::vectors::{LiveTrapChannel, SvcProbe, VectorBlueprint};

/// Maximum consecutive back-to-back claims of one IRQ line before [`StormGuardedIrqChip`] masks it.
const IRQ_STORM_STREAK_LIMIT: u32 = 64;

/// Decorator reporting early AArch64 `_start` and PL011 hardware bring-up before `origin.boot(...)`.
pub struct Aarch64BootKernel<K> {
    uart_region: MmioRegion,
    origin: K,
}

impl<K> Aarch64BootKernel<K> {
    /// Code-free constructor wrapping `origin` with early-boot hardware diagnostics.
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

/// Decorator around [`VectorBlueprint`] executing a live `svc #0` trap round-trip upon installation.
pub struct VerifiedVectors<V> {
    origin: V,
}

impl<V> VerifiedVectors<V> {
    /// Code-free constructor wrapping `origin` with live synchronous `SVC` verification.
    pub const fn new(origin: V) -> Self {
        Self { origin }
    }
}

impl<V: VectorBlueprint> VectorBlueprint for VerifiedVectors<V> {
    fn install(self, console: &mut dyn Console) -> LiveTrapChannel {
        let mut channel = self.origin.install(console);
        assert_ne!(channel.vbar_base(), 0);
        let expected = SyscallPayload::new(
            [0xbad6_e405, 11, 22, 33, 44, 55],
            CapTransfer::Move(CapSlot::new(7)),
        );
        SvcProbe::new(expected).fire();
        assert_eq!(
            channel.poll_event(),
            Some(KernelEvent::Syscall(expected)),
            "SVC synchronous trap probe failed to round-trip through VBAR_EL1"
        );

        // Verify EL0 Data Abort write permission-fault syndrome normalization (EC=0x24, WnR=1, DFSC=0x0f):
        let write_perm_esr = (0x24_u64 << 26) | (1_u64 << 6) | 0x0f;
        assert_eq!(
            TrapSyndrome::new(write_perm_esr, 0x0000_ffff_0000).to_kernel_event(&[0; 31]),
            Some(KernelEvent::PageFault(PageFaultRecord::new(
                0x0000_ffff_0000,
                AccessAttempt::Write,
                FaultKind::PermissionDenied,
            ))),
            "EL0 Data Abort syndrome normalization mismatch"
        );
        channel
    }
}

/// Decorator around [`GicBlueprint`] executing a live `SGI 0 -> VBAR_EL1 -> EOI` self-test.
pub struct VerifiedGic<G> {
    origin: G,
}

impl<G> VerifiedGic<G> {
    /// Code-free constructor wrapping `origin` with live GICv2 SGI delivery verification.
    pub const fn new(origin: G) -> Self {
        Self { origin }
    }
}

impl<G: GicBlueprint> GicBlueprint for VerifiedGic<G> {
    fn initialize(self, console: &mut dyn Console, traps: &LiveTrapChannel) -> LiveGicV2 {
        let mut live = self.origin.initialize(console, traps);
        {
            let mut safe = SafeGicV2::<_, 4>::new(&mut live);
            safe.unmask(IrqLine::new(0))
                .expect("failed to unmask GICv2 SGI 0");
        }
        let traps_before = traps.irq_trap_count();
        live.send_sgi_self(0);
        El1IrqWindow::new().pulse();

        assert!(
            traps.irq_trap_count() > traps_before,
            "GICv2 SGI 0 did not vector through VBAR_EL1"
        );
        {
            let mut safe = SafeGicV2::<_, 4>::new(&mut live);
            assert_eq!(
                safe.claim_pending(),
                Some(IrqLine::new(0)),
                "GICC_IAR did not yield SGI 0"
            );
            safe.complete(IrqLine::new(0))
                .expect("GICC_EOIR completion failed for SGI 0");
        }

        // Enqueue one pending SGI 0 so ActiveMicrokernel::step() also exercises runtime IRQ -> EOI:
        live.send_sgi_self(0);
        Scribe::new(TaggedConsole::new(console, "[TRAP ] "))
            .println("Self-test ok: SVC sync trap & GICv2 SGI 0 -> EOI verified");
        live
    }
}

/// Concrete [`badger_core::LiveKernel`] type produced by [`Aarch64HardwareKernel`].
pub type LiveAarch64Microkernel = ActiveMicrokernel<
    AsidCompensatedPlatform<
        Aarch64Platform<LiveTrapChannel, StormGuardedIrqChip<SafeGicV2<LiveGicV2, 16>>>,
    >,
>;

/// AArch64 hardware [`Kernel`] transitioning unarmed vector & GIC blueprints into
/// a decorated `badger-core` [`Microkernel`] without temporal coupling.
pub struct Aarch64HardwareKernel<V, G> {
    vectors: V,
    gic: G,
    cpu: Aarch64Cpu,
}

impl<V, G> Aarch64HardwareKernel<V, G> {
    /// Code-free constructor binding `vectors`, `gic`, and `cpu`.
    pub const fn new(vectors: V, gic: G, cpu: Aarch64Cpu) -> Self {
        Self { vectors, gic, cpu }
    }
}

impl<V: VectorBlueprint, G: GicBlueprint> Kernel for Aarch64HardwareKernel<V, G> {
    type Live = LiveAarch64Microkernel;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let traps = self.vectors.install(console);
        let live_gic = self.gic.initialize(console, &traps);
        let guarded_gic =
            StormGuardedIrqChip::new(IRQ_STORM_STREAK_LIMIT, SafeGicV2::<_, 16>::new(live_gic));

        LoggedKernel::new(Microkernel::new(AsidCompensatedPlatform::new(
            Aarch64Platform::new(self.cpu, traps, guarded_gic),
        )))
        .boot(console)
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
