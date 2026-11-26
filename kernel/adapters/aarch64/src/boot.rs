#![forbid(unsafe_code)]

use core::panic::PanicInfo;

use badger_core::{
    AccessAttempt, ActiveMicrokernel, AliasGuardedMmu, ArrayCapTable, AsidCompensatedPlatform,
    BoundedPageSpace, CapExchange, CapFault, CapSlot, CapTable, CapTransfer, Capability,
    ClampedTickReaction, Console, CoreReaction, DomainCapMmu, DomainId, DomainRealm, EventSource,
    FaultKind, FkPlatform, FrameDisposition, HardwareSubstrate, IrqChip, IrqLine, Kernel,
    KernelEvent, LoggedKernel, Microkernel, Mmu, OwnedMmu, PageAccess, PageFaultRecord,
    PeriodicTimerPlatform, PlatformFault, Reaction, RevokeDisposition, SafeCapTable,
    SandboxProfile, Scribe, SealedKernelMmu, StormGuardedIrqChip, SyscallPayload, TaggedConsole,
    TimeSource, Timer, TimerCap, TimerFault, TimerIrqEventSource, TimerQuantum, TimerRights,
    TransferOutcome, VirtualPage,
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
use crate::timer::{LiveGenericTimer, SafeGenericTimer, TimerBlueprint};
use crate::vectors::{LiveTrapChannel, SvcProbe, VectorBlueprint};

/// Maximum consecutive back-to-back claims of one IRQ line before [`StormGuardedIrqChip`] masks it.
const IRQ_STORM_STREAK_LIMIT: u32 = 64;
const BOOTSTRAP_IDENTITY_BASE: u64 = 0x4008_0000;
const KERNEL_SEAL_PROBE_VA: u64 = 0xffff_0000_0900_0000;
const PROBE_USER_VPAGE: u64 = 0x0000_0000_0040_0000;
const PROBE_MAGIC_WORD: u64 = 0xbad6_e405_4d4d_5534;
const SUB_FLOOR_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(10) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(100) {
    Some(q) => q,
    None => unreachable!(),
};
const REACTION_TICK_CEILING: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};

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
        let mut caps1 =
            SafeCapTable::new(SandboxProfile::APPLICATION, 8, 8, ArrayCapTable::<8>::new());
        let mut caps2 = SafeCapTable::new(
            SandboxProfile::PURE_COMPUTATION,
            8,
            8,
            ArrayCapTable::<8>::new(),
        );
        assert_eq!(
            caps2.grant(Capability::Timer(TimerCap::new(
                TimerRights::ReadClock,
                PROBE_TICK_QUANTUM,
            ))),
            Err(CapFault::KindForbidden),
            "PURE_COMPUTATION sandbox must reject TimerCap"
        );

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

        let allocated = CapExchange::new(&mut stack)
            .allocate_page(DomainRealm::new(dom1, &mut caps1))
            .expect("failed to allocate exclusive PageCap for TTBR0 probe");
        let frame = allocated.frame();
        let dom1_slot = allocated.slot();

        DomainCapMmu::new(dom1, &caps1, &mut stack)
            .map_page_slot(dom1_slot, user_page, PageAccess::ReadWrite)
            .expect("failed to install capability-gated 4-level TTBR0 ReadWrite page");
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

        // Freeze PageCap in Domain 1 and share Frozen PageCap into Domain 2 via CapExchange:
        let TransferOutcome::Delivered {
            receiver_slot: dom2_slot,
        } = CapExchange::new(&mut stack)
            .transfer(
                DomainRealm::new(dom1, &mut caps1),
                DomainRealm::new(dom2, &mut caps2),
                CapTransfer::Freeze(dom1_slot),
            )
            .expect("failed to freeze and share PageCap into Domain 2")
        else {
            panic!("expected Delivered Frozen slot");
        };

        // DomainCapMmu rejects ReadWrite on Domain 2's Frozen PageCap before touching PTEs:
        assert_eq!(
            DomainCapMmu::new(dom2, &caps2, &mut stack).map_page_slot(
                dom2_slot,
                user_page,
                PageAccess::ReadWrite,
            ),
            Err(CapFault::InsufficientRights)
        );

        stack
            .activate(dom1)
            .expect("failed to re-activate Domain 1");
        DomainCapMmu::new(dom1, &caps1, &mut stack)
            .map_page_slot(dom1_slot, user_page, PageAccess::ReadOnly)
            .expect("BBM ReadWrite -> ReadOnly remap failed");
        assert_eq!(slot.load(), PROBE_MAGIC_WORD);
        assert_eq!(probe.el0_read(), Some(frame));
        assert!(
            probe.el0_write().is_none() && probe.el1_write().is_none(),
            "Frozen ReadOnly page must fault on write in both EL0 and EL1"
        );

        DomainCapMmu::new(dom2, &caps2, &mut stack)
            .map_page_slot(dom2_slot, user_page, PageAccess::ReadOnly)
            .expect("failed to map shared Frozen PageCap into Domain 2");
        stack
            .activate(dom2)
            .expect("failed to switch to Domain 2 for Frozen read");
        assert_eq!(slot.load(), PROBE_MAGIC_WORD);
        assert!(probe.el0_write().is_none());

        // Cleanly unmap both domains, restore Domain::KERNEL, and revoke both Frozen PageCaps:
        DomainCapMmu::new(dom2, &caps2, &mut stack)
            .unmap_page(user_page)
            .expect("failed to unmap Dom 2");
        DomainCapMmu::new(dom1, &caps1, &mut stack)
            .unmap_page(user_page)
            .expect("failed to unmap Dom 1");
        stack
            .activate(DomainId::KERNEL)
            .expect("failed to restore KERNEL domain");

        assert!(
            probe.el1_read().is_none() && probe.el0_read().is_none(),
            "unmapped TTBR0 page must leave zero stale TLB translations"
        );
        assert!(matches!(
            CapExchange::new(&mut stack)
                .revoke_and_release(DomainRealm::new(dom2, &mut caps2), dom2_slot),
            Ok(RevokeDisposition::PageReleased {
                disposition: FrameDisposition::Retained { .. },
                ..
            })
        ));
        assert_eq!(
            CapExchange::new(&mut stack)
                .revoke_and_release(DomainRealm::new(dom1, &mut caps1), dom1_slot),
            Ok(RevokeDisposition::PageReleased {
                frame,
                disposition: FrameDisposition::ReclaimedFrozen,
            })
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

/// Live ARM Generic Timer (`CNTP_*_EL0` -> `PPI 30` -> `VBAR_EL1` -> `TimerIrqEventSource` ->
/// `CoreReaction`) hardware verification probe.
struct GenericTimerProbe<'a> {
    timer: &'a mut LiveGenericTimer,
    gic: &'a mut LiveGicV2,
    traps: &'a LiveTrapChannel,
}

impl<'a> GenericTimerProbe<'a> {
    fn new(
        timer: &'a mut LiveGenericTimer,
        gic: &'a mut LiveGicV2,
        traps: &'a LiveTrapChannel,
    ) -> Self {
        Self { timer, gic, traps }
    }

    fn verify(self) {
        let cpu = Aarch64Cpu::new();
        let ppi = self.timer.irq_line();
        let mut sink = FkPlatform::<1, 4>::new("aarch64", "EL1", cpu.capabilities());
        let mut reaction = CoreReaction::new();
        let pre_queued_sgi: Option<IrqLine>;

        {
            let mut safe_gic = SafeGicV2::<_, 4>::new(&mut *self.gic);
            let mut safe_timer = SafeGenericTimer::new(&mut *self.timer);

            pre_queued_sgi = safe_gic.claim_pending();
            if let Some(irq) = pre_queued_sgi {
                safe_gic
                    .complete(irq)
                    .expect("failed to complete pre-queued SGI before timer probe");
            }

            assert_eq!(
                safe_timer.arm(SUB_FLOOR_QUANTUM),
                Err(TimerFault::QuantumOutOfRange),
                "SafeGenericTimer failed to reject sub-50us quantum"
            );

            safe_gic
                .unmask(ppi)
                .expect("failed to unmask ARM Generic Timer PPI 30");
            safe_timer
                .arm(PROBE_TICK_QUANTUM)
                .expect("failed to arm 100us ARM Generic Timer probe");

            let traps_before = self.traps.irq_trap_count();
            for _ in 0..8 {
                cpu.wait_for_interrupt();
                El1IrqWindow::new().pulse();
                if let Some(event) =
                    TimerIrqEventSource::new(&mut safe_gic, &mut safe_timer).poll_event()
                {
                    reaction.react(event, &mut sink);
                    if reaction.uptime().nanos() > 0 {
                        break;
                    }
                }
            }

            assert!(
                self.traps.irq_trap_count() > traps_before,
                "ARM Generic Timer PPI 30 did not vector through VBAR_EL1"
            );
            assert!(
                reaction.uptime().nanos() >= PROBE_TICK_QUANTUM.nanos().get(),
                "MonotonicClock did not advance by at least the 100us probe quantum"
            );

            safe_gic
                .mask(ppi)
                .expect("failed to mask ARM Generic Timer PPI 30 after probe");
            safe_timer
                .disarm()
                .expect("failed to disarm ARM Generic Timer after probe");
            assert!(
                safe_gic.claim_pending().is_none(),
                "disarmed ARM Generic Timer left stale level-triggered PPI pending"
            );
        }

        if let Some(sgi) = pre_queued_sgi {
            self.gic.send_sgi_self(sgi.raw() as u8);
        }
    }
}

/// Decorator around [`TimerBlueprint`] verifying `EL0` counter gating (`TimerCap` hardware
/// enforcement) and live `CNTP -> GICv2 PPI 30 -> VBAR_EL1 -> MonotonicClock` tick delivery.
pub struct VerifiedTimer<T> {
    origin: T,
}

impl<T> VerifiedTimer<T> {
    /// Code-free constructor wrapping `origin` with live ARM Generic Timer hardware verification.
    pub const fn new(origin: T) -> Self {
        Self { origin }
    }
}

impl<T: TimerBlueprint> TimerBlueprint for VerifiedTimer<T> {
    fn initialize(
        self,
        console: &mut dyn Console,
        gic: &mut LiveGicV2,
        traps: &LiveTrapChannel,
        quantum: TimerQuantum,
    ) -> LiveGenericTimer {
        let mut live = self.origin.initialize(console, gic, traps, quantum);
        live.verify_el0_isolation();
        GenericTimerProbe::new(&mut live, gic, traps).verify();
        Scribe::new(TaggedConsole::new(console, "[TIME ] ")).println(
            "Self-test ok: CNTP PPI 30 -> VBAR_EL1 -> TimerTick & MonotonicClock verified",
        );
        live
    }
}

/// Decorated runtime AArch64 [`badger_core::Platform`] stack assembled by [`LiveInterrupts`].
type GuardedAarch64Platform<S = LiveTrapChannel> = PeriodicTimerPlatform<
    AsidCompensatedPlatform<
        Aarch64Platform<
            S,
            SealedKernelMmu<AliasGuardedMmu<SafeAarch64Mmu<LiveAarch64Mmu>, 64>>,
            StormGuardedIrqChip<SafeGicV2<LiveGicV2, 16>>,
            SafeGenericTimer<LiveGenericTimer>,
        >,
    >,
>;

/// Initialized interrupt-and-timer hardware pair encapsulating [`LiveGicV2`],
/// [`LiveGenericTimer`], and the steady-state [`TimerQuantum`] without anonymous tuples.
struct LiveInterrupts {
    gic: LiveGicV2,
    timer: LiveGenericTimer,
    quantum: TimerQuantum,
}

impl LiveInterrupts {
    fn into_periodic_platform<S>(
        self,
        cpu: Aarch64Cpu,
        traps: S,
        live_mmu: LiveAarch64Mmu,
    ) -> GuardedAarch64Platform<S> {
        let guarded_mmu = SealedKernelMmu::new(AliasGuardedMmu::new(SafeAarch64Mmu::new(live_mmu)));
        let guarded_gic =
            StormGuardedIrqChip::new(IRQ_STORM_STREAK_LIMIT, SafeGicV2::<_, 16>::new(self.gic));
        let guarded_timer = SafeGenericTimer::new(self.timer);

        PeriodicTimerPlatform::new(
            self.quantum,
            AsidCompensatedPlatform::new(Aarch64Platform::new(
                cpu,
                traps,
                HardwareSubstrate::new(guarded_mmu, guarded_gic, guarded_timer),
            )),
        )
    }
}

/// Cohesive interrupt-and-timer bootstrap stage pairing [`GicBlueprint`], [`TimerBlueprint`],
/// and the steady-state kernel [`TimerQuantum`].
pub struct InterruptStage<G, T> {
    gic: G,
    timer: T,
    quantum: TimerQuantum,
}

impl<G, T> InterruptStage<G, T> {
    /// Code-free constructor binding `gic`, `timer`, and steady-state `quantum`.
    pub const fn new(gic: G, timer: T, quantum: TimerQuantum) -> Self {
        Self {
            gic,
            timer,
            quantum,
        }
    }
}

impl<G: GicBlueprint, T: TimerBlueprint> InterruptStage<G, T> {
    fn initialize(self, console: &mut dyn Console, traps: &LiveTrapChannel) -> LiveInterrupts {
        let mut gic = self.gic.initialize(console, traps);
        let timer = self
            .timer
            .initialize(console, &mut gic, traps, self.quantum);
        LiveInterrupts {
            gic,
            timer,
            quantum: self.quantum,
        }
    }
}

/// Concrete [`badger_core::LiveKernel`] type produced by [`Aarch64HardwareKernel`].
pub type LiveAarch64Microkernel =
    ActiveMicrokernel<GuardedAarch64Platform, ClampedTickReaction<CoreReaction>>;

/// AArch64 hardware [`Kernel`] transitioning unarmed vector, MMU, GIC, and Generic Timer
/// blueprints into a decorated `badger-core` [`Microkernel`] without temporal coupling.
pub struct Aarch64HardwareKernel<V, M, G, T> {
    vectors: V,
    mmu: M,
    interrupts: InterruptStage<G, T>,
    cpu: Aarch64Cpu,
}

impl<V, M, G, T> Aarch64HardwareKernel<V, M, G, T> {
    /// Code-free constructor binding `vectors`, `mmu`, `interrupts`, and `cpu`.
    pub const fn new(
        vectors: V,
        mmu: M,
        interrupts: InterruptStage<G, T>,
        cpu: Aarch64Cpu,
    ) -> Self {
        Self {
            vectors,
            mmu,
            interrupts,
            cpu,
        }
    }
}

impl<V: VectorBlueprint, M: MmuBlueprint, G: GicBlueprint, T: TimerBlueprint> Kernel
    for Aarch64HardwareKernel<V, M, G, T>
{
    type Live = LiveAarch64Microkernel;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let traps = self.vectors.install(console);
        let live_mmu = self.mmu.initialize(console);
        let live_interrupts = self.interrupts.initialize(console, &traps);

        LoggedKernel::new(Microkernel::with_reaction(
            live_interrupts.into_periodic_platform(self.cpu, traps, live_mmu),
            ClampedTickReaction::new(REACTION_TICK_CEILING, CoreReaction::new()),
        ))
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
