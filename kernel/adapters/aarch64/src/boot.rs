#![forbid(unsafe_code)]

use core::panic::PanicInfo;

use badger_core::{
    AccessAttempt, ActiveMicrokernel, AliasGuardedMmu, AsidCompensatedPlatform, BoundedPageSpace,
    CapSlot, CapTransfer, Console, DomainId, EventSource, FaultKind, FrameDisposition, IrqChip,
    IrqLine, Kernel, KernelEvent, LoggedKernel, Microkernel, Mmu, OwnedMmu, OwnershipTransition,
    PageAccess, PageFaultRecord, PageMapping, PageSpace, PlatformFault, Scribe, SealedKernelMmu,
    StormGuardedIrqChip, SyscallPayload, TaggedConsole, VirtualPage,
};

use crate::cpu::{Aarch64Cpu, El1IrqWindow};
use crate::gic::{GicBlueprint, LiveGicV2, SafeGicV2};
use crate::mmio::MmioRegion;
use crate::mmu::{
    AddressProbe, FreeRamWindow, KernelImageLayout, LiveAarch64Mmu, MappedWordSlot, MmuBlueprint,
    SafeAarch64Mmu,
};
use crate::platform::Aarch64Platform;
use crate::syndrome::TrapSyndrome;
use crate::vectors::{LiveTrapChannel, SvcProbe, VectorBlueprint};

/// Maximum consecutive back-to-back claims of one IRQ line before [`StormGuardedIrqChip`] masks it.
const IRQ_STORM_STREAK_LIMIT: u32 = 64;
const BOOTSTRAP_IDENTITY_BASE: u64 = 0x4008_0000;
const KERNEL_SEAL_PROBE_VA: u64 = 0xffff_0000_0900_0000;
const PROBE_USER_VPAGE: u64 = 0x0000_0000_0040_0000;
const PROBE_MAGIC_WORD: u64 = 0xbad6_e405_4d4d_5534;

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
            .println("_start configured EL1, higher-half MMU trampoline, FP/SIMD, stack & .bss");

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

/// Live `TTBR0_EL1` multi-domain `ASID` isolation, Break-Before-Make, and `Frozen` sharing probe
/// exercising the composed [`OwnedMmu`] + [`AliasGuardedMmu`] + [`SealedKernelMmu`] decorator stack.
struct UserDomainProbe<'a> {
    live: &'a mut LiveAarch64Mmu,
}

impl<'a> UserDomainProbe<'a> {
    fn new(live: &'a mut LiveAarch64Mmu) -> Self {
        Self { live }
    }

    fn verify(self) {
        let space = BoundedPageSpace::<1, 16>::new(FreeRamWindow::new(16).span(), 8);
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let user_page =
            VirtualPage::from_aligned(PROBE_USER_VPAGE).expect("4 KiB-aligned probe VA");
        let kernel_page =
            VirtualPage::from_aligned(KERNEL_SEAL_PROBE_VA).expect("4 KiB-aligned kernel VA");
        let slot = MappedWordSlot::new(user_page);
        let probe = AddressProbe::new(user_page.raw());

        let mut stack = OwnedMmu::new(
            space,
            SealedKernelMmu::new(AliasGuardedMmu::<_, 16>::new(SafeAarch64Mmu::new(
                &mut *self.live,
            ))),
        );

        // SealedKernelMmu blocks post-boot TTBR1_EL1 kernel unmaps:
        assert_eq!(
            stack.unmap(DomainId::KERNEL, kernel_page),
            Err(PlatformFault::KernelSealed)
        );

        let frame = stack
            .allocate_exclusive(dom1)
            .expect("failed to allocate exclusive frame for TTBR0 probe");

        stack
            .map(PageMapping::new(
                dom1,
                user_page,
                frame,
                PageAccess::ReadWrite,
            ))
            .expect("failed to install 4-level TTBR0 ReadWrite page");
        stack.activate(dom1).expect("failed to activate Domain 1");
        assert_eq!(probe.el0_read(), Some(frame));
        assert_eq!(probe.el0_write(), Some(frame));
        slot.store(PROBE_MAGIC_WORD);
        assert_eq!(slot.load(), PROBE_MAGIC_WORD);

        // Switching to isolated Domain 2 must hide Domain 1's TTBR0 mapping via ASID + L0 root:
        stack.activate(dom2).expect("failed to activate Domain 2");
        assert!(
            probe.el0_read().is_none(),
            "Domain 2 must not see Domain 1's unshared TTBR0 page"
        );

        // Freeze frame and share read-only across Domain 1 & Domain 2 (Break-Before-Make):
        stack
            .transition(frame, OwnershipTransition::Freeze { owner: dom1 })
            .expect("failed to freeze probe frame");
        stack
            .transition(frame, OwnershipTransition::ShareFrozen)
            .expect("failed to add second frozen reader");

        // OwnedMmu automatically rejects ReadWrite on a Frozen frame without touching PTEs:
        assert_eq!(
            stack.map(PageMapping::new(
                dom2,
                user_page,
                frame,
                PageAccess::ReadWrite,
            )),
            Err(PlatformFault::FrameAliasForbidden)
        );

        stack
            .activate(dom1)
            .expect("failed to re-activate Domain 1");
        stack
            .map(PageMapping::new(
                dom1,
                user_page,
                frame,
                PageAccess::ReadOnly,
            ))
            .expect("BBM ReadWrite -> ReadOnly remap failed");
        assert_eq!(slot.load(), PROBE_MAGIC_WORD);
        assert_eq!(probe.el0_read(), Some(frame));
        assert!(
            probe.el0_write().is_none() && probe.el1_write().is_none(),
            "Frozen ReadOnly page must fault on write in both EL0 and EL1"
        );

        stack
            .map(PageMapping::new(
                dom2,
                user_page,
                frame,
                PageAccess::ReadOnly,
            ))
            .expect("failed to map shared Frozen page into Domain 2");
        stack
            .activate(dom2)
            .expect("failed to switch to Domain 2 for Frozen read");
        assert_eq!(slot.load(), PROBE_MAGIC_WORD);
        assert!(probe.el0_write().is_none());

        // Cleanly unmap both domains, reclaim the frame, and re-gate EPD0 in Domain::KERNEL:
        stack.unmap(dom2, user_page).expect("failed to unmap Dom 2");
        stack.unmap(dom1, user_page).expect("failed to unmap Dom 1");
        stack
            .activate(DomainId::KERNEL)
            .expect("failed to restore KERNEL domain");

        assert!(
            probe.el1_read().is_none() && probe.el0_read().is_none(),
            "unmapped TTBR0 page must leave zero stale TLB translations"
        );
        assert!(matches!(
            stack.release_frame(frame, dom2),
            Ok(FrameDisposition::Retained { .. })
        ));
        assert_eq!(
            stack.release_frame(frame, dom1),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
    }
}

/// Decorator around [`MmuBlueprint`] verifying live `TTBR1_EL1` `W^X`, the 4 KiB stack guard
/// page, `EPD0` identity tear-down, and `TTBR0_EL1` multi-domain `ASID` + `Frozen` sharing.
pub struct VerifiedMmu<M> {
    origin: M,
}

impl<M> VerifiedMmu<M> {
    /// Code-free constructor wrapping `origin` with live hardware `AT` & `TTBR0_EL1` self-tests.
    pub const fn new(origin: M) -> Self {
        Self { origin }
    }
}

impl<M: MmuBlueprint> MmuBlueprint for VerifiedMmu<M> {
    fn initialize(self, console: &mut dyn Console) -> LiveAarch64Mmu {
        let mut live = self.origin.initialize(console);
        KernelImageLayout::current().verify_protection(BOOTSTRAP_IDENTITY_BASE);
        UserDomainProbe::new(&mut live).verify();
        Scribe::new(TaggedConsole::new(console, "[MMU  ] "))
            .println("Self-test ok: TTBR1 W^X + guard page & TTBR0 ASID isolation verified");
        live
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
        Aarch64Platform<
            LiveTrapChannel,
            StormGuardedIrqChip<SafeGicV2<LiveGicV2, 16>>,
            SealedKernelMmu<AliasGuardedMmu<SafeAarch64Mmu<LiveAarch64Mmu>, 64>>,
        >,
    >,
>;

/// AArch64 hardware [`Kernel`] transitioning unarmed vector, MMU, and GIC blueprints into
/// a decorated `badger-core` [`Microkernel`] without temporal coupling.
pub struct Aarch64HardwareKernel<V, M, G> {
    vectors: V,
    mmu: M,
    gic: G,
    cpu: Aarch64Cpu,
}

impl<V, M, G> Aarch64HardwareKernel<V, M, G> {
    /// Code-free constructor binding `vectors`, `mmu`, `gic`, and `cpu`.
    pub const fn new(vectors: V, mmu: M, gic: G, cpu: Aarch64Cpu) -> Self {
        Self {
            vectors,
            mmu,
            gic,
            cpu,
        }
    }
}

impl<V: VectorBlueprint, M: MmuBlueprint, G: GicBlueprint> Kernel
    for Aarch64HardwareKernel<V, M, G>
{
    type Live = LiveAarch64Microkernel;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let traps = self.vectors.install(console);
        let live_mmu = self.mmu.initialize(console);
        let live_gic = self.gic.initialize(console, &traps);

        let guarded_gic =
            StormGuardedIrqChip::new(IRQ_STORM_STREAK_LIMIT, SafeGicV2::<_, 16>::new(live_gic));
        let guarded_mmu = SealedKernelMmu::new(AliasGuardedMmu::new(SafeAarch64Mmu::new(live_mmu)));

        LoggedKernel::new(Microkernel::new(AsidCompensatedPlatform::new(
            Aarch64Platform::new(self.cpu, traps, guarded_gic, guarded_mmu),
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
