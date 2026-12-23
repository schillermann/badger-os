#![forbid(unsafe_code)]

use core::panic::PanicInfo;

use badger_core::{
    AccessAttempt, ActiveMicrokernel, AdvanceOutcome, AliasGuardedMmu, ArrayCapTable,
    AsidCompensatedPlatform, BoundedPageSpace, CapExchange, CapFault, CapSlot, CapTable,
    CapTransfer, Capability, ChannelCap, ChannelRights, ClampedTickReaction, Console,
    ContiguousFramePool, CoreReaction, CpuQuota, DomainCapMmu, DomainId, DomainRealm, EndpointBank,
    EndpointId, EventSource, EventTarget, ExitReason, FakePlatform, FaultKind, FrameAddress,
    FrameDisposition, FrameFault, HardwareSubstrate, IpcReaction, IpcStatus, IpcVerb, IrqChip,
    IrqLine, Kernel, KernelEvent, KernelIntent, LoggedKernel, MemoryFault, Microkernel,
    MinBudgetSchedule, Mmu, OwnedMmu, OwnedPageSpace, PageAccess, PageFaultRecord,
    PeriodicTimerPlatform, PhysicalSpan, Platform, PlatformFault, ProcessBlueprint, ProcessCapOp,
    ProcessCapOutcome, ProcessFault, ProcessMemoryOp, ProcessMemoryOutcome, ProcessQuota,
    ProcessSpace, ProcessSpec, ProcessStep, ProcessTable, QuantumWindow, RamQuota, Reaction,
    RendezvousEndpointBank, RevokeDisposition, RoundRobinSchedule, SafeCapTable, SafeEndpointBank,
    SafeProcessSpace, SafeSchedule, SandboxProfile, ScheduleDecision, ScheduledReaction, Scribe,
    SealedKernelMmu, StormGuardedIrqChip, SyscallPayload, TaggedConsole, TaskBootstrap,
    TaskTransition, TimeSource, Timer, TimerCap, TimerFault, TimerIrqEventSource, TimerQuantum,
    TimerRights, TransferOutcome, VirtualPage,
};

use crate::context::{El0Blueprint, El0Program, LiveEl0Bank, SafeAarch64ContextBank};
use crate::cpu::{Aarch64Cpu, El1IrqWindow};
use crate::fdt::Aarch64Board;
use crate::gic::{GicBlueprint, LiveGicV2, SafeGicV2};
use crate::mmu::{
    AddressProbe, FreeRamWindow, KernelImageLayout, LiveAarch64Mmu, MappedWordSlot, MmuBlueprint,
    SafeAarch64Mmu,
};
use crate::platform::Aarch64Platform;
use crate::syndrome::TrapSyndrome;
use crate::timer::{LiveGenericTimer, SafeGenericTimer, TimerBlueprint};
use crate::vectors::{LiveTrapChannel, SvcProbe, VectorBlueprint};
use crate::virtio::OnceDmaSlot;

/// Maximum consecutive back-to-back claims of one IRQ line before [`StormGuardedIrqChip`] masks it.
const IRQ_STORM_STREAK_LIMIT: u32 = 64;
const MAX_KERNEL_DOMAINS: u16 = 64;
const MAX_SCHEDULED_TASKS: u16 = 32;
const BOOTSTRAP_IDENTITY_BASE: u64 = 0x4008_0000;
const KERNEL_SEAL_PROBE_VA: u64 = 0xffff_0000_0900_0000;
const PROBE_USER_VPAGE: u64 = 0x0000_0000_0040_0000;
const PROBE_DATA_VPAGE: u64 = 0x0000_0000_0040_1000;
const PROBE_OVER_QUOTA_VPAGE: u64 = 0x0000_0000_0040_2000;
const PROBE_USER_STACK_TOP: u64 = 0x0000_0000_0040_2000;
const PROBE_MAGIC_WORD: u64 = 0xbad6_e405_4d4d_5534;

const EL0_INTACT_SENTINEL: u64 = 0xcafe_0001;
const EL0_PEER_MARKER: u64 = 0xbad6_0002;
const EL0_SYSCALL_STAGE1: u64 = 0xee10_0001;
const EL0_SYSCALL_STAGE2: u64 = 0xee10_0002;
const EL0_STACK_CANARY_XOR: u64 = 0x9999 ^ 0x8888;
const EL0_IMBUED_REPLY_WORD: u64 = 0xacdc_2026;
const EL0_IPC_CLIENT_DONE: u64 = 0x7777;
const EL0_IPC_SERVER_DONE: u64 = 0x8888;
const EL0_IPC_EXPECTED_SUM: u64 = 0x10 + 0x20 + 0x30 + 0x40 + 0x50 + 0x60;
const EL0_IPC_MUTATED_ENVELOPE: u64 = 0x0000_bad6_cafe_0001 + 0x99;

const SUB_FLOOR_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(10) {
    Some(q) => q,
    None => unreachable!(),
};
const MIN_SCHED_SLICE: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_TICK_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(100) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_EL0_SLICE: TimerQuantum = match TimerQuantum::from_millis(1) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_TICK_CLAMP: TimerQuantum = match TimerQuantum::from_micros(1_500) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_CPU_BUDGET: TimerQuantum = match TimerQuantum::from_millis(3) {
    Some(q) => q,
    None => unreachable!(),
};
const PROBE_CPU_PERIOD: TimerQuantum = match TimerQuantum::from_millis(4) {
    Some(q) => q,
    None => unreachable!(),
};
const MAX_SCHED_SLICE: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};
const REACTION_TICK_CEILING: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};
const RUNTIME_SLICE_WINDOW: QuantumWindow =
    match QuantumWindow::new(MIN_SCHED_SLICE, MAX_SCHED_SLICE) {
        Some(w) => w,
        None => unreachable!(),
    };

/// Decorator reporting early AArch64 `_start`, FDT board discovery, and PL011 hardware bring-up
/// before `origin.boot(...)`.
pub struct Aarch64BootKernel<K> {
    board: Aarch64Board,
    origin: K,
}

impl<K> Aarch64BootKernel<K> {
    /// Code-free constructor wrapping `origin` with early-boot FDT & hardware diagnostics.
    pub const fn new(board: Aarch64Board, origin: K) -> Self {
        Self { board, origin }
    }
}

impl<K: Kernel> Kernel for Aarch64BootKernel<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Scribe::new(TaggedConsole::new(&mut *console, "[BOOT] "))
            .println("_start configured EL1, higher-half MMU trampoline, FP/SIMD, stack & .bss");

        let probe_frames = FreeRamWindow::new(16).span();
        let probe_base = probe_frames
            .frame_at(0)
            .expect("non-empty probe RAM window");
        let probe_span = PhysicalSpan::new(probe_base.raw(), (probe_frames.count() * 4096) as u64)
            .expect("valid probe RAM physical span");
        assert!(
            self.board.inventory().is_ram_usable(probe_span),
            "kernel free-RAM window lies outside FDT-discovered usable RAM or overlaps reserved space"
        );
        self.board.announce(&mut *console);

        Scribe::new(TaggedConsole::new(&mut *console, "[UART] ")).inscribe_line(format_args!(
            "PL011 active at {}",
            self.board.uart().higher_half()
        ));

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

        let mut guarded_mmu = GuardedMmu::<_, 16>::new(&mut *self.live);
        let mut stack = OwnedMmu::new(space, &mut guarded_mmu as &mut dyn Mmu);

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
        let mut sink = FakePlatform::<1, 4>::new("aarch64", "EL1", cpu.capabilities());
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

/// Named domain envelope encapsulating the sealed, alias-guarded AArch64 MMU stack (`R15`).
struct GuardedMmu<M, const ALIAS_CAP: usize> {
    inner: SealedKernelMmu<AliasGuardedMmu<SafeAarch64Mmu<M>, ALIAS_CAP>>,
}

impl<M, const ALIAS_CAP: usize> GuardedMmu<M, ALIAS_CAP> {
    const fn from_inner(
        inner: SealedKernelMmu<AliasGuardedMmu<SafeAarch64Mmu<M>, ALIAS_CAP>>,
    ) -> Self {
        Self { inner }
    }

    const fn new(mmu: M) -> Self {
        Self::from_inner(SealedKernelMmu::new(AliasGuardedMmu::new(
            SafeAarch64Mmu::new(mmu),
        )))
    }
}

impl<M: Mmu, const ALIAS_CAP: usize> Mmu for GuardedMmu<M, ALIAS_CAP> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.inner.activate(domain)
    }

    fn map(&mut self, mapping: badger_core::PageMapping) -> Result<(), PlatformFault> {
        self.inner.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.inner.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.inner.flush_tlb()
    }
}

/// Named domain envelope encapsulating the storm-guarded GICv2 interrupt controller (`R15`).
struct GuardedGic<G> {
    inner: StormGuardedIrqChip<SafeGicV2<G, 16>>,
}

impl<G> GuardedGic<G> {
    const fn from_inner(inner: StormGuardedIrqChip<SafeGicV2<G, 16>>) -> Self {
        Self { inner }
    }

    const fn new(gic: G) -> Self {
        Self::from_inner(StormGuardedIrqChip::new(
            IRQ_STORM_STREAK_LIMIT,
            SafeGicV2::new(gic),
        ))
    }
}

impl<G: IrqChip> IrqChip for GuardedGic<G> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), badger_core::IrqFault> {
        self.inner.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), badger_core::IrqFault> {
        self.inner.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.inner.claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), badger_core::IrqFault> {
        self.inner.complete(irq)
    }
}

type RuntimeHardwarePlatform = Aarch64Platform<
    LiveTrapChannel,
    &'static mut dyn Mmu,
    &'static mut dyn IrqChip,
    &'static mut dyn Timer,
    SafeAarch64ContextBank<LiveEl0Bank>,
>;

static RUNTIME_MMU: OnceDmaSlot<Option<GuardedMmu<LiveAarch64Mmu, 64>>> = OnceDmaSlot::new(None);
static RUNTIME_GIC: OnceDmaSlot<Option<GuardedGic<LiveGicV2>>> = OnceDmaSlot::new(None);
static RUNTIME_TIMER: OnceDmaSlot<Option<SafeGenericTimer<LiveGenericTimer>>> =
    OnceDmaSlot::new(None);
static RUNTIME_PLATFORM: OnceDmaSlot<Option<RuntimeHardwarePlatform>> = OnceDmaSlot::new(None);
static RUNTIME_COMPENSATED: OnceDmaSlot<
    Option<AsidCompensatedPlatform<&'static mut dyn Platform>>,
> = OnceDmaSlot::new(None);
static RUNTIME_SCHEDULE: OnceDmaSlot<Option<GuardedSchedule>> = OnceDmaSlot::new(None);

/// Flat runtime AArch64 [`Platform`] erasing hardware decorators across `&'static mut dyn`
/// boundaries so the kernel carries zero nested generic platform towers (`R15`).
pub type GuardedAarch64Platform = PeriodicTimerPlatform<&'static mut dyn Platform>;

/// Initialized interrupt-and-timer hardware pair encapsulating [`LiveGicV2`],
/// [`LiveGenericTimer`], and the steady-state [`TimerQuantum`] without anonymous tuples.
pub struct LiveInterrupts {
    gic: LiveGicV2,
    timer: LiveGenericTimer,
    quantum: TimerQuantum,
}

impl LiveInterrupts {
    /// Runs `action` against a flat, stack-erased `&mut dyn Platform` for boot-time hardware
    /// probes without nesting generic platform towers (`R15`).
    pub(crate) fn with_probe_platform<const ALIAS_CAP: usize, R>(
        &mut self,
        cpu: Aarch64Cpu,
        traps: &mut LiveTrapChannel,
        mmu: &mut LiveAarch64Mmu,
        el0: &mut LiveEl0Bank,
        action: impl FnOnce(&mut dyn Platform) -> R,
    ) -> R {
        let mut guarded_mmu = GuardedMmu::<_, ALIAS_CAP>::new(mmu);
        let mut guarded_gic = GuardedGic::new(&mut self.gic);
        let mut safe_timer = SafeGenericTimer::new(&mut self.timer);
        let substrate = HardwareSubstrate::with_contexts(
            &mut guarded_mmu as &mut dyn Mmu,
            &mut guarded_gic as &mut dyn IrqChip,
            &mut safe_timer as &mut dyn Timer,
            SafeAarch64ContextBank::new(el0),
        );
        let mut raw = Aarch64Platform::new(cpu, traps, substrate);
        let mut compensated = AsidCompensatedPlatform::new(&mut raw as &mut dyn Platform);
        action(&mut compensated as &mut dyn Platform)
    }

    fn into_periodic_platform(
        self,
        cpu: Aarch64Cpu,
        traps: LiveTrapChannel,
        live_mmu: LiveAarch64Mmu,
        live_el0: LiveEl0Bank,
    ) -> GuardedAarch64Platform {
        let mmu: &'static mut dyn Mmu = RUNTIME_MMU.take().insert(GuardedMmu::new(live_mmu));
        let gic: &'static mut dyn IrqChip = RUNTIME_GIC.take().insert(GuardedGic::new(self.gic));
        let timer: &'static mut dyn Timer = RUNTIME_TIMER
            .take()
            .insert(SafeGenericTimer::new(self.timer));
        let substrate = HardwareSubstrate::with_contexts(
            mmu,
            gic,
            timer,
            SafeAarch64ContextBank::new(live_el0),
        );
        let raw: &'static mut dyn Platform = RUNTIME_PLATFORM
            .take()
            .insert(Aarch64Platform::new(cpu, traps, substrate));
        let compensated: &'static mut dyn Platform = RUNTIME_COMPENSATED
            .take()
            .insert(AsidCompensatedPlatform::new(raw));
        PeriodicTimerPlatform::new(self.quantum, compensated)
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

/// Cohesive `EL0` process image installer allocating, populating, and `W^X`-freezing a process's
/// `code_vpage` (`ReadExecute`) and `data_vpage` (`ReadWrite`) across any [`ProcessSpace`].
#[derive(Clone, Copy)]
struct El0ProcessSeed {
    blueprint: ProcessBlueprint,
    program: El0Program,
    code_vpage: VirtualPage,
    data_vpage: VirtualPage,
}

impl El0ProcessSeed {
    const fn new(
        blueprint: ProcessBlueprint,
        program: El0Program,
        code_vpage: VirtualPage,
        data_vpage: VirtualPage,
    ) -> Self {
        Self {
            blueprint,
            program,
            code_vpage,
            data_vpage,
        }
    }

    fn spawn_and_load<R: ProcessSpace, P: Platform>(
        self,
        space: &mut R,
        platform: &mut P,
    ) -> ScheduleDecision {
        let domain = self.blueprint.domain();
        let decision = space
            .spawn(self.blueprint, platform)
            .expect("failed to spawn EL0 probe process");

        let ProcessMemoryOutcome::Allocated(code_alloc) = space
            .apply_memory(
                domain,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: self.code_vpage,
                    access: PageAccess::ReadWrite,
                },
                platform,
            )
            .expect("failed to allocate EL0 code page")
        else {
            unreachable!("AllocateAndMap yields Allocated");
        };
        space
            .apply_memory(
                domain,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: self.data_vpage,
                    access: PageAccess::ReadWrite,
                },
                platform,
            )
            .expect("failed to allocate EL0 data/stack page");

        platform
            .apply(KernelIntent::ActivateDomain(domain))
            .expect("failed to activate EL0 domain for image seeding");
        MappedWordSlot::at_offset(self.data_vpage, 0).store(0);
        MappedWordSlot::at_offset(self.data_vpage, 1).store(0);
        self.program.install_into(self.code_vpage);

        space
            .apply_memory(
                domain,
                ProcessMemoryOp::FreezeAndRemap {
                    slot: code_alloc.slot(),
                    vpage: self.code_vpage,
                    access: PageAccess::ReadExecute,
                },
                platform,
            )
            .expect("failed to freeze EL0 code page into W^X ReadExecute");

        decision
    }
}

/// Cohesive state-machine progression of the two-process `EL0` preemption & `CpuQuota` trial,
/// replacing loose boolean flags and temporal coupling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreemptionMilestone {
    /// Both `Domain 1` and `Domain 2` are active in rotation awaiting `Domain 2`'s syscalls.
    RunningPair,
    /// `Domain 2` exited cleanly; awaiting `Domain 1`'s `CpuQuota` exhaustion into `KERNEL` idle.
    AwaitingThrottleIdle,
    /// `Domain 1` is `Throttled` while CPU idles in `KERNEL`; awaiting window replenishment.
    AwaitingReplenish,
    /// `Domain 1` replenished its `CpuQuota` window and switched back from `KERNEL` idle.
    Verified,
}

/// [`EventTarget`] driving `EL0` timer preemption, `ASID` switches, and `ImbueRegisters` replies
/// via `KernelEvent::deliver` without external `match event` branching.
struct PreemptionProbeTarget<'a, R> {
    space: &'a mut R,
    data_vpage: VirtualPage,
    milestone: PreemptionMilestone,
}

impl<'a, R> PreemptionProbeTarget<'a, R> {
    const fn new(space: &'a mut R, data_vpage: VirtualPage) -> Self {
        Self {
            space,
            data_vpage,
            milestone: PreemptionMilestone::RunningPair,
        }
    }
}

impl<P: Platform, R: ProcessSpace> EventTarget<P> for PreemptionProbeTarget<'_, R> {
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        let dom2 = DomainId::new(2);
        match payload.words()[0] {
            EL0_SYSCALL_STAGE1 => {
                assert_eq!(
                    payload.words()[1],
                    EL0_STACK_CANARY_XOR,
                    "EL0 SP_EL0 stack push/pop canary mismatch"
                );
                self.space
                    .advance(
                        ProcessStep::ImbueReply {
                            domain: dom2,
                            payload: SyscallPayload::new(
                                [EL0_IMBUED_REPLY_WORD, 0, 0, 0, 0, 0],
                                CapTransfer::None,
                            ),
                        },
                        platform,
                    )
                    .expect("failed to imbue reply into dom2");
                self.space
                    .advance(
                        ProcessStep::Transition {
                            domain: dom2,
                            action: TaskTransition::Yield,
                        },
                        platform,
                    )
                    .expect("failed to yield dom2 back to dom1");
            }
            EL0_SYSCALL_STAGE2 => {
                assert_eq!(
                    MappedWordSlot::at_offset(self.data_vpage, 0).load(),
                    EL0_PEER_MARKER,
                    "Domain 2 private data page marker missing"
                );
                assert_eq!(
                    MappedWordSlot::at_offset(self.data_vpage, 1).load(),
                    EL0_IMBUED_REPLY_WORD,
                    "Domain 2 did not observe imbued x0 reply in EL0"
                );
                let AdvanceOutcome::Scheduled(after_exit) = self
                    .space
                    .advance(
                        ProcessStep::Transition {
                            domain: dom2,
                            action: TaskTransition::Terminate(ExitReason::Normal(0)),
                        },
                        platform,
                    )
                    .expect("failed to terminate dom2")
                else {
                    unreachable!("Terminate yields Scheduled");
                };
                self.milestone = if after_exit.resulting_domain() == DomainId::KERNEL {
                    PreemptionMilestone::AwaitingReplenish
                } else {
                    PreemptionMilestone::AwaitingThrottleIdle
                };
            }
            other => panic!("unexpected EL0 syscall tag {other:#x}"),
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, _platform: &mut P) {
        panic!("unexpected EL0 fault during preemption test: {fault}");
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        platform
            .apply(KernelIntent::AcknowledgeIrq(irq))
            .expect("failed to acknowledge peripheral IRQ");
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        let AdvanceOutcome::Scheduled(decision) = self
            .space
            .advance(ProcessStep::Tick { delta_ns }, platform)
            .expect("preemptive tick dispatch failed")
        else {
            unreachable!("Tick yields Scheduled");
        };

        let dom1 = DomainId::new(1);
        match (self.milestone, decision) {
            (PreemptionMilestone::AwaitingThrottleIdle, _)
                if decision.resulting_domain() == DomainId::KERNEL =>
            {
                self.milestone = PreemptionMilestone::AwaitingReplenish;
            }
            (PreemptionMilestone::AwaitingReplenish, ScheduleDecision::SwitchTo(target))
                if target == dom1 =>
            {
                self.milestone = PreemptionMilestone::Verified;
            }
            _ => {}
        }
    }
}

/// [`EventTarget`] verifying and containing an unauthorized `EL0` `CNTPCT_EL0` hardware trap.
struct TimerLockdownTarget<'a, R> {
    space: &'a mut R,
    expected_pc: u64,
    contained: Option<DomainId>,
}

impl<'a, R> TimerLockdownTarget<'a, R> {
    const fn new(space: &'a mut R, expected_pc: u64) -> Self {
        Self {
            space,
            expected_pc,
            contained: None,
        }
    }
}

impl<P: Platform, R: ProcessSpace> EventTarget<P> for TimerLockdownTarget<'_, R> {
    fn on_page_fault(&mut self, fault: PageFaultRecord, platform: &mut P) {
        assert_eq!(fault.address(), self.expected_pc);
        assert_eq!(fault.kind(), FaultKind::PrivilegeViolation);
        let AdvanceOutcome::FaultContained(outcome) = self
            .space
            .advance(ProcessStep::ContainFault(fault), platform)
            .expect("failed to contain EL0 TimerCap privilege violation")
        else {
            unreachable!("ContainFault while EL0 task active yields FaultContained");
        };
        self.contained = Some(outcome.culprit());
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        platform
            .apply(KernelIntent::AcknowledgeIrq(irq))
            .expect("EOI failed");
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        let _ = self
            .space
            .advance(ProcessStep::Tick { delta_ns }, platform)
            .expect("tick before TimerCap trap failed");
    }
}

/// Live bare-metal `EL0` preemption, `ASID` context-switch, CPU/RAM quota, and `TimerCap`
/// hardware trap verification probe.
struct El0PreemptionProbe<'a> {
    mmu: &'a mut LiveAarch64Mmu,
    interrupts: &'a mut LiveInterrupts,
    el0: &'a mut LiveEl0Bank,
    traps: &'a mut LiveTrapChannel,
}

impl<'a> El0PreemptionProbe<'a> {
    fn new(
        mmu: &'a mut LiveAarch64Mmu,
        interrupts: &'a mut LiveInterrupts,
        el0: &'a mut LiveEl0Bank,
        traps: &'a mut LiveTrapChannel,
    ) -> Self {
        Self {
            mmu,
            interrupts,
            el0,
            traps,
        }
    }

    fn verify(self, cpu: Aarch64Cpu) {
        let pre_queued_sgi: Option<IrqLine>;
        {
            let mut drain_gic = SafeGicV2::<_, 4>::new(&mut self.interrupts.gic);
            pre_queued_sgi = drain_gic.claim_pending();
            if let Some(irq) = pre_queued_sgi {
                drain_gic
                    .complete(irq)
                    .expect("failed to complete pre-queued SGI before EL0 probe");
            }
        }

        let code_vpage = VirtualPage::from_aligned(PROBE_USER_VPAGE).expect("aligned code VA");
        let data_vpage = VirtualPage::from_aligned(PROBE_DATA_VPAGE).expect("aligned data VA");
        let over_vpage =
            VirtualPage::from_aligned(PROBE_OVER_QUOTA_VPAGE).expect("aligned extra VA");
        let mut pool = ContiguousFramePool::<1>::new(FreeRamWindow::new(16).span());

        self.interrupts.with_probe_platform::<32, _>(
            cpu,
            self.traps,
            self.mmu,
            self.el0,
            |mut platform| {
                let mut rr = RoundRobinSchedule::<8>::new();
                let mut safe_schedule = SafeSchedule::new(
                    MAX_KERNEL_DOMAINS,
                    8,
                    RUNTIME_SLICE_WINDOW,
                    PROBE_TICK_CLAMP,
                    &mut rr as &mut dyn badger_core::Schedule,
                );
                let mut schedule = MinBudgetSchedule::new(
                    MIN_SCHED_SLICE,
                    &mut safe_schedule as &mut dyn badger_core::Schedule,
                );
                let mut page_space = OwnedPageSpace::<_, 16>::new(&mut pool);
                let mut table = ProcessTable::<_, _, 8, 8>::new(
                    &mut schedule as &mut dyn badger_core::Schedule,
                    &mut page_space as &mut dyn badger_core::PageSpace,
                );
                let mut space = SafeProcessSpace::new(MAX_KERNEL_DOMAINS, 8, &mut table);

                let dom1 = DomainId::new(1);
                let dom2 = DomainId::new(2);
                let dom3 = DomainId::new(3);
                let two_pages = RamQuota::from_pages(2).expect("2-page RamQuota");

                // 1. Spawn Process 1 (RamQuota = 1 Exclusive page after code freeze -> 2-page cap tested):
                let bp1 = ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(
                            dom1,
                            code_vpage.raw(),
                            PROBE_USER_STACK_TOP,
                            data_vpage.raw(),
                        )
                        .expect("valid dom1 TaskBootstrap"),
                        ProcessQuota::new(
                            PROBE_EL0_SLICE,
                            CpuQuota::new(PROBE_CPU_BUDGET, PROBE_CPU_PERIOD)
                                .expect("valid dom1 CpuQuota"),
                            RamQuota::from_pages(1).expect("1-page Exclusive RamQuota"),
                        )
                        .expect("valid dom1 ProcessQuota"),
                    ),
                );
                assert_eq!(
                    space.spawn(bp1, &mut platform),
                    Ok(ScheduleDecision::SwitchTo(dom1))
                );
                let ProcessMemoryOutcome::Allocated(code1) = space
                    .apply_memory(
                        dom1,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: code_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        &mut platform,
                    )
                    .expect("failed to allocate dom1 code page")
                else {
                    unreachable!("AllocateAndMap yields Allocated");
                };
                // 2nd Exclusive allocation before freezing code1 exceeds 1-page RamQuota:
                assert_eq!(
                    space.apply_memory(
                        dom1,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: over_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        &mut platform,
                    ),
                    Err(ProcessFault::Capability(CapFault::Memory(
                        MemoryFault::Pool(FrameFault::QuotaExceeded)
                    ))),
                    "SafeProcessSpace failed to enforce 1-page Exclusive RamQuota on Domain 1"
                );
                El0Program::ComputeLoop.install_into(code_vpage);
                space
                    .apply_memory(
                        dom1,
                        ProcessMemoryOp::FreezeAndRemap {
                            slot: code1.slot(),
                            vpage: code_vpage,
                            access: PageAccess::ReadExecute,
                        },
                        &mut platform,
                    )
                    .expect("failed to freeze dom1 code page");
                // Freezing code1 credited Domain 1's Exclusive quota back to 0/1 -> data_vpage now succeeds:
                space
                    .apply_memory(
                        dom1,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: data_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        &mut platform,
                    )
                    .expect("failed to allocate dom1 data/stack page after code freeze");
                MappedWordSlot::at_offset(data_vpage, 0).store(0);
                MappedWordSlot::at_offset(data_vpage, 1).store(0);

                // 2. Spawn Process 2 via El0ProcessSeed at identical VAs in ASID 2:
                let bp2 = ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(
                            dom2,
                            code_vpage.raw(),
                            PROBE_USER_STACK_TOP,
                            data_vpage.raw(),
                        )
                        .expect("valid dom2 TaskBootstrap"),
                        ProcessQuota::new(
                            PROBE_EL0_SLICE,
                            CpuQuota::unbounded(PROBE_CPU_PERIOD),
                            two_pages,
                        )
                        .expect("valid dom2 ProcessQuota"),
                    ),
                );
                assert_eq!(
                    El0ProcessSeed::new(bp2, El0Program::SyscallTask, code_vpage, data_vpage)
                        .spawn_and_load(&mut space, &mut platform),
                    ScheduleDecision::Unchanged(dom1)
                );
                platform
                    .apply(KernelIntent::ActivateDomain(dom1))
                    .expect("failed to restore dom1 before entering EL0");
                platform
                    .apply(KernelIntent::ArmTimer(PROBE_EL0_SLICE))
                    .expect("failed to arm 1ms preemption timer for EL0 probe");

                // 3. Drive real hardware EL0 preemption, ASID switches, and CpuQuota throttling via EventTarget:
                let mut trial = PreemptionProbeTarget::new(&mut space, data_vpage);
                for _ in 0..64 {
                    platform.next_event().deliver(&mut platform, &mut trial);
                    if trial.milestone == PreemptionMilestone::Verified {
                        break;
                    }
                }
                assert_eq!(
                    trial.milestone,
                    PreemptionMilestone::Verified,
                    "EL0 preemption + CpuQuota throttle/replenish cycle did not complete"
                );

                // Confirm resumed Domain 1 advances its counter with intact GPR/SIMD/TPIDR_EL0 state:
                for _ in 0..8 {
                    let _ = platform.next_event();
                    platform
                        .apply(KernelIntent::ActivateDomain(dom1))
                        .expect("failed to inspect dom1 memory");
                    if MappedWordSlot::at_offset(data_vpage, 0).load() > 0 {
                        break;
                    }
                }
                assert!(
                    MappedWordSlot::at_offset(data_vpage, 0).load() > 0,
                    "Domain 1 EL0 compute loop never advanced its iteration counter"
                );
                assert_eq!(
                MappedWordSlot::at_offset(data_vpage, 1).load(),
                EL0_INTACT_SENTINEL,
                "Domain 1 GPR/SIMD/TPIDR_EL0 registers were corrupted across EL0 context switches"
            );
                space
                    .advance(
                        ProcessStep::Transition {
                            domain: dom1,
                            action: TaskTransition::Terminate(ExitReason::Normal(0)),
                        },
                        &mut platform,
                    )
                    .expect("failed to terminate dom1");

                // 4. Spawn Domain 3 (PURE_COMPUTATION) attempting direct `mrs x0, cntpct_el0`:
                let bp3 = ProcessBlueprint::new(
                    SandboxProfile::PURE_COMPUTATION,
                    4,
                    ProcessSpec::new(
                        TaskBootstrap::new(dom3, code_vpage.raw(), PROBE_USER_STACK_TOP, 0)
                            .expect("valid dom3 TaskBootstrap"),
                        ProcessQuota::new(
                            PROBE_EL0_SLICE,
                            CpuQuota::unbounded(PROBE_CPU_PERIOD),
                            two_pages,
                        )
                        .expect("valid dom3 ProcessQuota"),
                    ),
                );
                El0ProcessSeed::new(bp3, El0Program::TimerTrapProbe, code_vpage, data_vpage)
                    .spawn_and_load(&mut space, &mut platform);

                let mut lockdown = TimerLockdownTarget::new(&mut space, code_vpage.raw());
                for _ in 0..8 {
                    platform.next_event().deliver(&mut platform, &mut lockdown);
                    if lockdown.contained.is_some() {
                        break;
                    }
                }
                assert_eq!(
                    lockdown.contained,
                    Some(dom3),
                    "CNTKCTL_EL1 failed to trap unauthorized EL0 CNTPCT_EL0 read"
                );

                platform
                    .apply(KernelIntent::DisarmTimer)
                    .expect("failed to disarm timer after EL0 self-test");
                platform
                    .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                    .expect("failed to restore KERNEL domain after EL0 self-test");
            },
        );

        assert_eq!(
            pool.available(),
            16,
            "SafeProcessSpace termination leaked physical RAM frames"
        );
        if let Some(sgi) = pre_queued_sgi {
            self.interrupts.gic.send_sgi_self(sgi.raw() as u8);
        }
    }
}

/// Decorator around [`El0Blueprint`] executing live bare-metal `EL0` preemption, `ASID`
/// context-switch, CPU/RAM quota, and `TimerCap` trap verification upon initialization.
pub struct VerifiedEl0<E> {
    origin: E,
}

impl<E> VerifiedEl0<E> {
    /// Code-free constructor wrapping `origin` with live `EL0` hardware verification.
    pub const fn new(origin: E) -> Self {
        Self { origin }
    }
}

impl<E: El0Blueprint> El0Blueprint for VerifiedEl0<E> {
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        let mut live_el0 = self.origin.initialize(console, cpu, mmu, interrupts, traps);
        El0PreemptionProbe::new(mmu, interrupts, &mut live_el0, traps).verify(cpu);
        Scribe::new(TaggedConsole::new(console, "[SCHED] ")).println(
            "Self-test ok: EL0 preemption, ASID context switch, CPU/RAM quotas & TimerCap trap verified",
        );
        live_el0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IpcProbeStage {
    AwaitingServerReceive,
    AwaitingClientFinish,
    AwaitingRevokedServer,
    Verified,
}

#[derive(Clone, Copy)]
struct IpcProbeLayout {
    data_vpage: VirtualPage,
    envelope_vpage: VirtualPage,
    envelope_frame: FrameAddress,
}

struct IpcProbeTarget<'a, R, B, Next> {
    reaction: &'a mut IpcReaction<R, B, Next>,
    layout: IpcProbeLayout,
    endpoint: EndpointId,
    stage: IpcProbeStage,
}

impl<'a, R, B, Next> IpcProbeTarget<'a, R, B, Next> {
    const fn new(
        reaction: &'a mut IpcReaction<R, B, Next>,
        layout: IpcProbeLayout,
        endpoint: EndpointId,
    ) -> Self {
        Self {
            reaction,
            layout,
            endpoint,
            stage: IpcProbeStage::AwaitingServerReceive,
        }
    }
}

impl<P: Platform, R: ProcessSpace, B: EndpointBank, Next: Reaction> EventTarget<P>
    for IpcProbeTarget<'_, R, B, Next>
{
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let probe = AddressProbe::new(self.layout.envelope_vpage.raw());

        if payload.control().verb() == IpcVerb::Raw && payload.words()[0] == EL0_IPC_CLIENT_DONE {
            assert_eq!(self.stage, IpcProbeStage::AwaitingClientFinish);
            platform
                .apply(KernelIntent::ActivateDomain(dom1))
                .expect("failed to activate dom1 for IPC verification");
            assert_eq!(
                MappedWordSlot::at_offset(self.layout.data_vpage, 0).load(),
                EL0_IPC_EXPECTED_SUM,
                "EL0 client did not receive expected 6-word RPC sum"
            );
            assert_eq!(
                MappedWordSlot::at_offset(self.layout.data_vpage, 1).load(),
                EL0_IPC_MUTATED_ENVELOPE,
                "EL0 client did not receive mutated zero-copy envelope word"
            );
            assert_eq!(
                MappedWordSlot::at_offset(self.layout.data_vpage, 2).load(),
                2,
                "EL0 client x6 did not report Delivered + Freeze(2)"
            );
            let returned_slot =
                CapSlot::new(MappedWordSlot::at_offset(self.layout.data_vpage, 3).load() as u16);
            assert_eq!(returned_slot, CapSlot::new(3));

            // Verify Server's ReadWrite mapping at envelope_vpage was automatically downgraded
            // to ReadOnly on Reply+Freeze so Client can simultaneously map it ReadOnly:
            platform
                .apply(KernelIntent::ActivateDomain(dom2))
                .expect("failed to inspect dom2 downgraded PTE");
            assert_eq!(probe.el0_read(), Some(self.layout.envelope_frame));
            assert!(
                probe.el0_write().is_none(),
                "Freeze failed to downgrade sender ReadWrite PTE to ReadOnly"
            );

            self.reaction
                .apply_memory(
                    dom1,
                    ProcessMemoryOp::MapSlot {
                        slot: returned_slot,
                        vpage: self.layout.envelope_vpage,
                        access: PageAccess::ReadOnly,
                    },
                    platform,
                )
                .expect("failed to map returned Frozen envelope page into dom1");
            platform
                .apply(KernelIntent::ActivateDomain(dom1))
                .expect("failed to activate dom1 to read shared Frozen page");
            assert_eq!(probe.el0_read(), Some(self.layout.envelope_frame));
            assert!(probe.el0_write().is_none());
            assert_eq!(
                MappedWordSlot::at_offset(self.layout.envelope_vpage, 0).load(),
                EL0_IPC_MUTATED_ENVELOPE
            );

            self.reaction
                .terminate(dom1, ExitReason::Normal(0), platform)
                .expect("failed to terminate IPC client dom1");
            self.reaction
                .revoke_endpoint(self.endpoint, platform)
                .expect("failed to revoke IPC session endpoint");
            self.stage = IpcProbeStage::AwaitingRevokedServer;
            return;
        }

        if payload.control().verb() == IpcVerb::Raw && payload.words()[0] == EL0_IPC_SERVER_DONE {
            assert_eq!(self.stage, IpcProbeStage::AwaitingRevokedServer);
            platform
                .apply(KernelIntent::ActivateDomain(dom2))
                .expect("failed to activate dom2 for revocation check");
            assert_eq!(
                MappedWordSlot::at_offset(self.layout.data_vpage, 0).load(),
                EL0_IPC_EXPECTED_SUM
            );
            let status_byte =
                ((MappedWordSlot::at_offset(self.layout.data_vpage, 2).load() >> 16) & 0xff) as u8;
            assert_eq!(
                IpcStatus::from_abi_byte(status_byte),
                IpcStatus::EndpointClosed,
                "Blocked EL0 server was not woken with EndpointClosed on session revocation"
            );
            self.reaction
                .terminate(dom2, ExitReason::Normal(0), platform)
                .expect("failed to terminate IPC server dom2");
            self.stage = IpcProbeStage::Verified;
            return;
        }

        let is_first_recv = self.stage == IpcProbeStage::AwaitingServerReceive
            && payload.control().verb() == IpcVerb::Receive;
        self.reaction.react(KernelEvent::Syscall(payload), platform);

        if is_first_recv {
            // Confirm Domain 1's TTBR0 mapping at envelope_vpage was automatically unmapped on Move:
            platform
                .apply(KernelIntent::ActivateDomain(dom1))
                .expect("failed to inspect dom1 TTBR0 after Move");
            assert!(
                probe.el0_read().is_none(),
                "Zero-copy CapTransfer::Move failed to unmap sender TTBR0 page"
            );

            // Map the newly delivered Exclusive PageCap (slot 3) into Server Domain 2 and resume dom2:
            assert_eq!(
                self.reaction.apply_memory(
                    dom2,
                    ProcessMemoryOp::MapSlot {
                        slot: CapSlot::new(3),
                        vpage: self.layout.envelope_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    platform,
                ),
                Ok(ProcessMemoryOutcome::Mapped(self.layout.envelope_frame))
            );
            platform
                .apply(KernelIntent::ActivateDomain(dom2))
                .expect("failed to reactivate dom2 after mapping moved envelope page");
            self.stage = IpcProbeStage::AwaitingClientFinish;
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, _platform: &mut P) {
        panic!("unexpected EL0 fault during unified IPC self-test: {fault}");
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        platform
            .apply(KernelIntent::AcknowledgeIrq(irq))
            .expect("failed to acknowledge IRQ during IPC self-test");
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        self.reaction
            .react(KernelEvent::TimerTick { delta_ns }, platform);
    }
}

/// Live bare-metal `EL0 <-> EL0` unified IPC (`6` registers + zero-copy `Move`/`Freeze` +
/// `RevocationEpoch` session revocation) hardware self-test.
struct El0IpcProbe<'a> {
    mmu: &'a mut LiveAarch64Mmu,
    interrupts: &'a mut LiveInterrupts,
    el0: &'a mut LiveEl0Bank,
    traps: &'a mut LiveTrapChannel,
}

impl<'a> El0IpcProbe<'a> {
    const fn new(
        mmu: &'a mut LiveAarch64Mmu,
        interrupts: &'a mut LiveInterrupts,
        el0: &'a mut LiveEl0Bank,
        traps: &'a mut LiveTrapChannel,
    ) -> Self {
        Self {
            mmu,
            interrupts,
            el0,
            traps,
        }
    }

    fn verify(self, cpu: Aarch64Cpu) {
        let code_vpage = VirtualPage::from_aligned(PROBE_USER_VPAGE).expect("aligned code VA");
        let data_vpage = VirtualPage::from_aligned(PROBE_DATA_VPAGE).expect("aligned data VA");
        let envelope_vpage =
            VirtualPage::from_aligned(PROBE_OVER_QUOTA_VPAGE).expect("aligned envelope VA");
        let mut pool = ContiguousFramePool::<1>::new(FreeRamWindow::new(16).span());

        self.interrupts.with_probe_platform::<32, _>(
            cpu,
            self.traps,
            self.mmu,
            self.el0,
            |mut platform| {
                let mut rr = RoundRobinSchedule::<8>::new();
                let mut safe_schedule = SafeSchedule::new(
                    MAX_KERNEL_DOMAINS,
                    8,
                    RUNTIME_SLICE_WINDOW,
                    PROBE_TICK_CLAMP,
                    &mut rr as &mut dyn badger_core::Schedule,
                );
                let mut schedule = MinBudgetSchedule::new(
                    MIN_SCHED_SLICE,
                    &mut safe_schedule as &mut dyn badger_core::Schedule,
                );
                let mut page_space = OwnedPageSpace::<_, 16>::new(&mut pool);
                let mut table = ProcessTable::<_, _, 8, 8>::new(
                    &mut schedule as &mut dyn badger_core::Schedule,
                    &mut page_space as &mut dyn badger_core::PageSpace,
                );
                let mut processes = SafeProcessSpace::new(MAX_KERNEL_DOMAINS, 8, &mut table);
                let mut raw_endpoints = RendezvousEndpointBank::<8, 4>::new();
                let mut endpoints =
                    SafeEndpointBank::new(16, 8, &mut raw_endpoints as &mut dyn EndpointBank);

                let endpoint = EndpointId::new(1);
                let epoch0 = endpoints
                    .open_endpoint(endpoint)
                    .expect("failed to open IPC endpoint 1");

                let dom1 = DomainId::new(1);
                let dom2 = DomainId::new(2);
                let quota = ProcessQuota::new(
                    PROBE_EL0_SLICE,
                    CpuQuota::unbounded(PROBE_CPU_PERIOD),
                    RamQuota::from_pages(4).expect("4-page RamQuota"),
                )
                .expect("valid IPC ProcessQuota");

                let bp1 = ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(
                            dom1,
                            code_vpage.raw(),
                            PROBE_USER_STACK_TOP,
                            data_vpage.raw(),
                        )
                        .expect("valid dom1 bootstrap"),
                        quota,
                    ),
                );
                let bp2 = ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(
                            dom2,
                            code_vpage.raw(),
                            PROBE_USER_STACK_TOP,
                            data_vpage.raw(),
                        )
                        .expect("valid dom2 bootstrap"),
                        quota,
                    ),
                );

                // Spawn & load EL0 Client (dom1, slots 0..1) and EL0 Server (dom2, slots 0..1):
                assert_eq!(
                    El0ProcessSeed::new(bp1, El0Program::IpcClient, code_vpage, data_vpage)
                        .spawn_and_load(&mut processes, &mut platform),
                    ScheduleDecision::SwitchTo(dom1)
                );
                assert_eq!(
                    El0ProcessSeed::new(bp2, El0Program::IpcServer, code_vpage, data_vpage)
                        .spawn_and_load(&mut processes, &mut platform),
                    ScheduleDecision::Unchanged(dom1)
                );

                let mut reaction =
                    IpcReaction::with_active(processes, endpoints, dom1, CoreReaction::new());

                // Grant Bidirectional ChannelCaps at slot 2 in both dom1 and dom2:
                assert_eq!(
                    reaction.apply_capability(
                        ProcessCapOp::Grant {
                            domain: dom1,
                            cap: Capability::Channel(ChannelCap::with_epoch(
                                endpoint,
                                ChannelRights::Bidirectional,
                                epoch0,
                            )),
                        },
                        &mut platform,
                    ),
                    Ok(ProcessCapOutcome::Granted(CapSlot::new(2)))
                );
                assert_eq!(
                    reaction.apply_capability(
                        ProcessCapOp::Grant {
                            domain: dom2,
                            cap: Capability::Channel(ChannelCap::with_epoch(
                                endpoint,
                                ChannelRights::Bidirectional,
                                epoch0,
                            )),
                        },
                        &mut platform,
                    ),
                    Ok(ProcessCapOutcome::Granted(CapSlot::new(2)))
                );

                // Allocate 4 KiB Exclusive envelope page at slot 3 in dom1:
                let ProcessMemoryOutcome::Allocated(env_alloc) = reaction
                    .apply_memory(
                        dom1,
                        ProcessMemoryOp::AllocateAndMap {
                            vpage: envelope_vpage,
                            access: PageAccess::ReadWrite,
                        },
                        &mut platform,
                    )
                    .expect("failed to allocate IPC envelope page in dom1")
                else {
                    unreachable!("AllocateAndMap yields Allocated");
                };
                assert_eq!(env_alloc.slot(), CapSlot::new(3));

                platform
                    .apply(KernelIntent::ActivateDomain(dom1))
                    .expect("failed to activate dom1 before EL0 IPC trial");

                let layout = IpcProbeLayout {
                    data_vpage,
                    envelope_vpage,
                    envelope_frame: env_alloc.frame(),
                };
                let mut target = IpcProbeTarget::new(&mut reaction, layout, endpoint);
                for _ in 0..16 {
                    platform.next_event().deliver(&mut platform, &mut target);
                    if target.stage == IpcProbeStage::Verified {
                        break;
                    }
                }
                assert_eq!(
                    target.stage,
                    IpcProbeStage::Verified,
                    "EL0 <-> EL0 unified IPC hardware probe did not reach Verified stage"
                );

                platform
                    .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                    .expect("failed to restore KERNEL domain after IPC probe");
            },
        );

        assert_eq!(
            pool.available(),
            16,
            "EL0 unified IPC probe leaked physical RAM frames"
        );
    }
}

/// Decorator around [`El0Blueprint`] executing live bare-metal `EL0 <-> EL0` unified IPC
/// (`Call`/`Receive`/`Reply` + zero-copy `Move`/`Freeze` + `RevocationEpoch` revocation) verification.
pub struct VerifiedIpc<E> {
    origin: E,
}

impl<E> VerifiedIpc<E> {
    /// Code-free constructor wrapping `origin` with live `EL0` IPC hardware verification.
    pub const fn new(origin: E) -> Self {
        Self { origin }
    }
}

impl<E: El0Blueprint> El0Blueprint for VerifiedIpc<E> {
    fn initialize(
        self,
        console: &mut dyn Console,
        cpu: Aarch64Cpu,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveEl0Bank {
        let mut live_el0 = self.origin.initialize(console, cpu, mmu, interrupts, traps);
        El0IpcProbe::new(mmu, interrupts, &mut live_el0, traps).verify(cpu);
        Scribe::new(TaggedConsole::new(console, "[IPC  ] ")).println(
            "Self-test ok: 6-word EL0 Call/Reply + zero-copy Move unmap & Freeze share verified",
        );
        live_el0
    }
}

/// Initialized processor-and-`EL0` execution pair avoiding anonymous tuples.
struct LiveExecution {
    cpu: Aarch64Cpu,
    el0: LiveEl0Bank,
}

/// Cohesive processor-and-`EL0` execution bootstrap stage pairing [`Aarch64Cpu`] and [`El0Blueprint`].
pub struct ExecutionStage<E> {
    cpu: Aarch64Cpu,
    el0: E,
}

impl<E> ExecutionStage<E> {
    /// Code-free constructor binding `cpu` and `el0` blueprint.
    pub const fn new(cpu: Aarch64Cpu, el0: E) -> Self {
        Self { cpu, el0 }
    }
}

impl<E: El0Blueprint> ExecutionStage<E> {
    fn initialize(
        self,
        console: &mut dyn Console,
        mmu: &mut LiveAarch64Mmu,
        interrupts: &mut LiveInterrupts,
        traps: &mut LiveTrapChannel,
    ) -> LiveExecution {
        let el0 = self
            .el0
            .initialize(console, self.cpu, mmu, interrupts, traps);
        LiveExecution { cpu: self.cpu, el0 }
    }
}

#[cfg(feature = "profile-desktop")]
type BaseReaction = crate::desktop::DisplayIrqReaction<CoreReaction>;
#[cfg(not(feature = "profile-desktop"))]
type BaseReaction = CoreReaction;

/// Named envelope encapsulating the runtime preemptive scheduler stack (`R15`).
struct GuardedSchedule {
    inner: MinBudgetSchedule<SafeSchedule<RoundRobinSchedule<32>>>,
}

impl GuardedSchedule {
    const fn from_inner(inner: MinBudgetSchedule<SafeSchedule<RoundRobinSchedule<32>>>) -> Self {
        Self { inner }
    }

    fn runtime() -> Self {
        Self::from_inner(MinBudgetSchedule::new(
            MIN_SCHED_SLICE,
            SafeSchedule::new(
                MAX_KERNEL_DOMAINS,
                MAX_SCHEDULED_TASKS,
                RUNTIME_SLICE_WINDOW,
                REACTION_TICK_CEILING,
                RoundRobinSchedule::new(),
            ),
        ))
    }
}

impl badger_core::Schedule for GuardedSchedule {
    fn admit(&mut self, spec: ProcessSpec) -> Result<ScheduleDecision, badger_core::ScheduleFault> {
        self.inner.admit(spec)
    }

    fn on_tick(&mut self, delta_ns: u64) -> ScheduleDecision {
        self.inner.on_tick(delta_ns)
    }

    fn transition_task(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
    ) -> Result<ScheduleDecision, badger_core::ScheduleFault> {
        self.inner.transition_task(domain, action)
    }

    fn fault_active(&mut self, kind: FaultKind) -> Option<badger_core::FaultOutcome> {
        self.inner.fault_active(kind)
    }
}

/// Named envelope encapsulating the decorated runtime `badger-core` reaction pipeline (`R15`).
pub struct RuntimeReaction {
    inner: ClampedTickReaction<
        ScheduledReaction<&'static mut dyn badger_core::Schedule, BaseReaction>,
    >,
}

impl RuntimeReaction {
    const fn from_inner(
        inner: ClampedTickReaction<
            ScheduledReaction<&'static mut dyn badger_core::Schedule, BaseReaction>,
        >,
    ) -> Self {
        Self { inner }
    }

    fn new(base: BaseReaction) -> Self {
        let schedule: &'static mut dyn badger_core::Schedule =
            RUNTIME_SCHEDULE.take().insert(GuardedSchedule::runtime());
        Self::from_inner(ClampedTickReaction::new(
            REACTION_TICK_CEILING,
            ScheduledReaction::new(schedule, base),
        ))
    }
}

impl Reaction for RuntimeReaction {
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform) {
        self.inner.react(event, platform);
    }
}

impl TimeSource for RuntimeReaction {
    fn uptime(&self) -> badger_core::MonotonicClock {
        self.inner.uptime()
    }
}

/// Concrete [`badger_core::LiveKernel`] type produced by [`Aarch64HardwareKernel`].
pub type LiveAarch64Microkernel = ActiveMicrokernel<GuardedAarch64Platform, RuntimeReaction>;

/// AArch64 hardware [`Kernel`] transitioning unarmed vector, MMU, GIC/Timer, and `EL0` context
/// blueprints into a decorated `badger-core` [`Microkernel`] without temporal coupling.
pub struct Aarch64HardwareKernel<V, M, G, T, E> {
    vectors: V,
    mmu: M,
    interrupts: InterruptStage<G, T>,
    execution: ExecutionStage<E>,
}

impl<V, M, G, T, E> Aarch64HardwareKernel<V, M, G, T, E> {
    /// Code-free constructor binding `vectors`, `mmu`, `interrupts`, and `execution`.
    pub const fn new(
        vectors: V,
        mmu: M,
        interrupts: InterruptStage<G, T>,
        execution: ExecutionStage<E>,
    ) -> Self {
        Self {
            vectors,
            mmu,
            interrupts,
            execution,
        }
    }
}

impl<V: VectorBlueprint, M: MmuBlueprint, G: GicBlueprint, T: TimerBlueprint, E: El0Blueprint>
    Kernel for Aarch64HardwareKernel<V, M, G, T, E>
{
    type Live = LiveAarch64Microkernel;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        let mut traps = self.vectors.install(console);
        let mut live_mmu = self.mmu.initialize(console);
        let mut live_interrupts = self.interrupts.initialize(console, &traps);
        let live_exec =
            self.execution
                .initialize(console, &mut live_mmu, &mut live_interrupts, &mut traps);

        #[cfg(feature = "profile-desktop")]
        let base_reaction = crate::desktop::DisplayIrqReaction::new(CoreReaction::new());
        #[cfg(not(feature = "profile-desktop"))]
        let base_reaction = CoreReaction::new();

        let platform =
            live_interrupts.into_periodic_platform(live_exec.cpu, traps, live_mmu, live_exec.el0);
        let reaction = RuntimeReaction::new(base_reaction);
        LoggedKernel::new(Microkernel::with_reaction(platform, reaction)).boot(console)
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
