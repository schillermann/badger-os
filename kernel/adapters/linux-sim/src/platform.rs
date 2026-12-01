use std::collections::{BTreeMap, VecDeque};
use std::thread;

use badger_core::{
    AsidSupport, CapTransfer, Console, ContextBank, ContextFault, DmaStreamId, DomainId,
    EventSource, FkIrqChip, FkTimer, FrameAddress, HardwareCapabilities, IommuSupport, IrqLine,
    KernelEvent, KernelIntent, Mmu, PacSupport, PageAccess, PageMapping, Platform, PlatformFault,
    SafeContextBank, SafeTimer, Scribe, SyscallPayload, TaskBootstrap, Timer, TimerIrqEventSource,
    TimerQuantum, VirtualPage,
};

const MAX_SIM_DOMAINS: u16 = 64;
const SIM_TIMER_IRQ: IrqLine = IrqLine::new(30);
const SIM_MIN_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const SIM_MAX_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(1_000) {
    Some(q) => q,
    None => unreachable!(),
};

/// Cohesive simulated interrupt-and-timer plane inside [`LinuxSimPlatform`].
struct SimulatedInterrupts {
    irq_chip: FkIrqChip<64, 16>,
    timer: SafeTimer<FkTimer<16>>,
}

impl SimulatedInterrupts {
    const fn new() -> Self {
        Self {
            irq_chip: FkIrqChip::new(),
            timer: SafeTimer::new(
                SIM_MIN_QUANTUM,
                SIM_MAX_QUANTUM,
                FkTimer::new(SIM_TIMER_IRQ),
            ),
        }
    }

    fn poll_event(&mut self) -> Option<KernelEvent> {
        if let Some(pending) =
            TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
        {
            return Some(pending);
        }
        self.irq_chip.raise_if_unmasked(self.timer.irq_line());
        TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
    }
}

/// Software protection-domain translation table implementing [`Mmu`] inside [`LinuxSimPlatform`].
struct SimulatedMmu {
    active_domain: DomainId,
    mappings: BTreeMap<(DomainId, VirtualPage), (FrameAddress, PageAccess)>,
    tlb_flushes: usize,
}

impl SimulatedMmu {
    const fn new() -> Self {
        Self {
            active_domain: DomainId::KERNEL,
            mappings: BTreeMap::new(),
            tlb_flushes: 0,
        }
    }
}

impl Mmu for SimulatedMmu {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.active_domain = domain;
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.mappings.insert(
            (mapping.domain(), mapping.page()),
            (mapping.frame(), mapping.access()),
        );
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.mappings
            .remove(&(domain, page))
            .map(|_| ())
            .ok_or(PlatformFault::NotMapped)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.tlb_flushes = self.tlb_flushes.saturating_add(1);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SimulatedTaskFrame {
    bootstrap: TaskBootstrap,
    registers: SyscallPayload,
}

/// Hosted user-context bank storing simulated `EL0` register frames per [`DomainId`].
struct SimulatedContexts {
    selected: DomainId,
    tasks: BTreeMap<DomainId, SimulatedTaskFrame>,
}

impl SimulatedContexts {
    const fn new() -> Self {
        Self {
            selected: DomainId::KERNEL,
            tasks: BTreeMap::new(),
        }
    }
}

impl ContextBank for SimulatedContexts {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let initial_regs =
            SyscallPayload::new([bootstrap.arg0(), 0, 0, 0, 0, 0], CapTransfer::None);
        self.tasks.insert(
            bootstrap.domain(),
            SimulatedTaskFrame {
                bootstrap,
                registers: initial_regs,
            },
        );
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.selected = domain;
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        let slot = self
            .tasks
            .get_mut(&domain)
            .ok_or(ContextFault::NotSpawned)?;
        slot.registers = payload;
        Ok(())
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.tasks.remove(&domain).ok_or(ContextFault::NotSpawned)?;
        if self.selected == domain {
            self.selected = DomainId::KERNEL;
        }
        Ok(())
    }
}

/// Cohesive protection-domain and user-context plane inside [`LinuxSimPlatform`].
struct SimulatedExecution {
    mmu: SimulatedMmu,
    contexts: SafeContextBank<SimulatedContexts, 1>,
    quiesced_streams: Vec<DmaStreamId>,
}

impl SimulatedExecution {
    const fn new() -> Self {
        Self {
            mmu: SimulatedMmu::new(),
            contexts: SafeContextBank::new(MAX_SIM_DOMAINS, SimulatedContexts::new()),
            quiesced_streams: Vec::new(),
        }
    }
}

/// Synthetic global and domain-scoped trap queue driving deterministic host scenarios.
struct SimulatedEventBus {
    global: VecDeque<KernelEvent>,
    domain_traps: BTreeMap<DomainId, VecDeque<KernelEvent>>,
}

impl SimulatedEventBus {
    const fn new() -> Self {
        Self {
            global: VecDeque::new(),
            domain_traps: BTreeMap::new(),
        }
    }

    fn push_global(&mut self, event: KernelEvent) {
        self.global.push_back(event);
    }

    fn push_domain_trap(&mut self, domain: DomainId, event: KernelEvent) {
        self.domain_traps
            .entry(domain)
            .or_default()
            .push_back(event);
    }

    fn pop_next(&mut self, active_domain: DomainId) -> Option<KernelEvent> {
        if let Some(ev) = self.global.pop_front() {
            return Some(ev);
        }
        if active_domain != DomainId::KERNEL {
            if let Some(queue) = self.domain_traps.get_mut(&active_domain) {
                if let Some(trap) = queue.pop_front() {
                    return Some(trap);
                }
            }
        }
        None
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.domain_traps.remove(&domain);
    }
}

/// Hosted Linux user-space [`Platform`] emulating protection domains, `EL0` contexts, TLB shootdowns, and timer ticks.
pub struct LinuxSimPlatform {
    capabilities: HardwareCapabilities,
    execution: SimulatedExecution,
    interrupts: SimulatedInterrupts,
    events: SimulatedEventBus,
}

impl LinuxSimPlatform {
    /// Primary code-free constructor binding configurable [`HardwareCapabilities`].
    pub const fn with_capabilities(capabilities: HardwareCapabilities) -> Self {
        Self {
            capabilities,
            execution: SimulatedExecution::new(),
            interrupts: SimulatedInterrupts::new(),
            events: SimulatedEventBus::new(),
        }
    }

    /// Secondary constructor creating the default Linux host simulator profile
    /// (software-flushed TLB, safe-Rust DMA policy).
    pub const fn new() -> Self {
        Self::with_capabilities(HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        ))
    }

    /// Queues a synthetic [`KernelEvent`] for deterministic simulation scenarios.
    pub fn enqueue_event(&mut self, event: KernelEvent) {
        self.events.push_global(event);
    }

    /// Queues a synthetic `EL0` synchronous trap (`Syscall` or `PageFault`) delivered strictly
    /// when `domain` is the currently active protection domain.
    pub fn enqueue_domain_trap(&mut self, domain: DomainId, event: KernelEvent) {
        self.events.push_domain_trap(domain, event);
    }

    /// Returns the currently active simulated [`DomainId`].
    pub const fn active_domain(&self) -> DomainId {
        self.execution.mmu.active_domain
    }

    /// Returns the simulated `(FrameAddress, PageAccess)` mapped at `(domain, page)`.
    #[must_use]
    pub fn mapping_at(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.execution.mmu.mappings.get(&(domain, page)).copied()
    }

    /// Returns the number of simulated `FlushTlb` intents executed.
    pub const fn tlb_flushes(&self) -> usize {
        self.execution.mmu.tlb_flushes
    }

    /// Returns hardware DMA stream IDs commanded to quiesce after driver crash/termination.
    #[must_use]
    pub fn quiesced_dma_streams(&self) -> &[DmaStreamId] {
        &self.execution.quiesced_streams
    }
}

impl Default for LinuxSimPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for LinuxSimPlatform {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} (linux-sim) active in host user-space",
            std::env::consts::ARCH
        ));
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities
    }

    fn next_event(&mut self) -> KernelEvent {
        thread::yield_now();
        let active = self.execution.mmu.active_domain;
        self.events
            .pop_next(active)
            .or_else(|| self.interrupts.poll_event())
            .unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::RetireTask(retired) => self.events.purge_domain(retired),
            KernelIntent::QuiesceDma(stream) => self.execution.quiesced_streams.push(stream),
            _ => {}
        }
        intent.execute(
            &mut self.execution.mmu,
            &mut self.interrupts.irq_chip,
            &mut self.interrupts.timer,
            &mut self.execution.contexts,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::{
        AccessAttempt, AsidCompensatedPlatform, BoundedPageSpace, CheckedMmuPlatform, CoreReaction,
        CpuQuota, ExitReason, FaultKind, FkConsole, FrameDisposition, FrameSpan, Kernel,
        LiveKernel, Microkernel, OwnershipGuardedPlatform, OwnershipTransition, PageFaultRecord,
        PageSpace, PeriodicTimerPlatform, ProcessBlueprint, ProcessFault, ProcessMemoryOp,
        ProcessQuota, ProcessSpace, ProcessSpec, ProcessStep, ProcessTable, RamQuota,
        RoundRobinSchedule, SafeProcessSpace, SandboxProfile, ScheduledReaction, TaskTransition,
    };

    #[test]
    fn linux_sim_platform_tracks_mappings_and_compensates_missing_asid() {
        let mut sim = LinuxSimPlatform::new();
        assert_eq!(sim.active_domain(), DomainId::KERNEL);

        let dom1 = DomainId::new(1);
        let vpage = VirtualPage::from_page_number(16);
        let frame = FrameAddress::from_frame_index(64);

        {
            let mut decorated =
                CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim));
            decorated.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
            decorated
                .apply(KernelIntent::MapPage {
                    domain: dom1,
                    page: vpage,
                    frame,
                    access: PageAccess::ReadWrite,
                })
                .unwrap();
        }

        assert_eq!(sim.active_domain(), dom1);
        assert_eq!(sim.tlb_flushes(), 1);
        assert_eq!(
            sim.mapping_at(dom1, vpage),
            Some((frame, PageAccess::ReadWrite))
        );

        sim.apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        })
        .unwrap();
        assert_eq!(
            sim.apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            }),
            Err(PlatformFault::NotMapped)
        );
    }

    #[test]
    fn decorated_linux_sim_enforces_zero_copy_move_and_frozen_sharing() {
        let mut sim = LinuxSimPlatform::new();
        let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 16);
        let space = BoundedPageSpace::<1, 16>::new(ram_span, 8);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_page_number(32);

        let mut stack = OwnershipGuardedPlatform::new(
            space,
            CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim)),
        );

        // 1. Allocate Exclusive frame to dom1 and map ReadWrite:
        let frame = stack.allocate_exclusive(dom1).unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 2. Zero-copy move from dom1 -> dom2 requires unmapping from dom1 first:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .transition(
                frame,
                OwnershipTransition::Move {
                    from: dom1,
                    to: dom2,
                },
            )
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 3. Freeze in dom2 and share read-only into dom1 simultaneously:
        stack
            .transition(frame, OwnershipTransition::Freeze { owner: dom2 })
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();
        stack
            .transition(frame, OwnershipTransition::ShareFrozen)
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();

        // 4. Unmap and release both reader holds:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom2,
                page: vpage,
            })
            .unwrap();
        assert!(matches!(
            stack.release_frame(frame, dom1),
            Ok(FrameDisposition::Retained { .. })
        ));
        assert_eq!(
            stack.release_frame(frame, dom2),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
    }

    #[test]
    fn linux_sim_periodic_timer_drives_kernel_monotonic_clock() {
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let mut sim = LinuxSimPlatform::new();

        // Disarmed by default -> IdleWake:
        assert_eq!(sim.next_event(), KernelEvent::IdleWake);

        let mut boot_log = FkConsole::<512>::new();
        let mut live = Microkernel::new(PeriodicTimerPlatform::new(
            ten_ms,
            AsidCompensatedPlatform::new(&mut sim),
        ))
        .boot(&mut boot_log);

        for _ in 0..4 {
            live.step();
        }
        assert_eq!(live.uptime_ns(), 40_000_000);
    }

    #[test]
    fn linux_sim_preemptive_schedule_switches_domains_compensates_tlb_and_contains_faults() {
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let fifty_ms = TimerQuantum::from_millis(50).unwrap();
        let mut sim = LinuxSimPlatform::new();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        sim.enqueue_domain_trap(
            dom2,
            KernelEvent::PageFault(PageFaultRecord::new(
                0x0,
                AccessAttempt::Write,
                FaultKind::Unmapped,
            )),
        );

        let mut reaction =
            ScheduledReaction::new(RoundRobinSchedule::<4>::new(), CoreReaction::new());
        let spec1 = ProcessSpec::new(
            TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
            ProcessQuota::new(
                ten_ms,
                CpuQuota::new(ten_ms, fifty_ms).unwrap(),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
        );
        let spec2 = ProcessSpec::new(
            TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
            ProcessQuota::new(
                ten_ms,
                CpuQuota::unbounded(fifty_ms),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
        );

        let mut boot_log = FkConsole::<512>::new();
        {
            let mut platform =
                PeriodicTimerPlatform::new(ten_ms, AsidCompensatedPlatform::new(&mut sim));
            reaction.spawn_on(spec1, &mut platform).unwrap();
            reaction.spawn_on(spec2, &mut platform).unwrap();

            let mut live = Microkernel::with_reaction(platform, reaction).boot(&mut boot_log);
            // Note: Microkernel::boot activated DomainId::KERNEL, then first 10ms tick throttles dom1 -> switches to dom2:
            live.step();
            // Next step runs dom2's queued PageFault -> retires dom2 -> drops to KERNEL (since dom1 is still throttled!):
            live.step();
        }

        assert_eq!(sim.active_domain(), DomainId::KERNEL);
        assert!(sim.tlb_flushes() >= 2);

        // Attempting to re-spawn still-alive dom1 on the same ContextBank is blocked by SafeContextBank:
        let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 4);
        let space = BoundedPageSpace::<1, 4>::new(ram_span, 4);
        let mut proc_space = SafeProcessSpace::new(
            64,
            4,
            ProcessTable::<_, _, 4, 4>::new(RoundRobinSchedule::<4>::new(), space),
        );
        assert_eq!(
            proc_space.spawn(
                ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec1),
                &mut sim
            ),
            Err(ProcessFault::Platform(PlatformFault::Context(
                ContextFault::AlreadySpawned
            )))
        );

        // Spawning fresh dom3 allocates, maps, and cleanly tears down on termination:
        let dom3 = DomainId::new(3);
        let spec3 = ProcessSpec::new(
            TaskBootstrap::new(dom3, 0x40_0000, 0x40_2000, 3).unwrap(),
            spec1.quota(),
        );
        let vpage = VirtualPage::from_aligned(0x0080_0000).unwrap();
        proc_space
            .spawn(
                ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec3),
                &mut sim,
            )
            .unwrap();
        proc_space
            .apply_memory(
                dom3,
                ProcessMemoryOp::AllocateAndMap {
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap();
        assert!(sim.mapping_at(dom3, vpage).is_some());
        proc_space
            .advance(
                ProcessStep::Transition {
                    domain: dom3,
                    action: TaskTransition::Terminate(ExitReason::Normal(0)),
                },
                &mut sim,
            )
            .unwrap();
        assert!(sim.mapping_at(dom3, vpage).is_none());
    }

    #[test]
    fn linux_sim_unified_ipc_routes_six_word_rpc_and_unmaps_moved_page_from_sender() {
        use badger_core::{
            CapSlot, CapTransfer, Capability, ChannelCap, ChannelRights, CoreReaction, EndpointId,
            FkProcessSpace, IpcReaction, IpcVerb, ProcessCapOp, ProcessCapOutcome,
            ProcessMemoryOutcome, Reaction, RendezvousEndpointBank, SafeEndpointBank,
            SyscallPayload,
        };

        let mut sim = LinuxSimPlatform::new();
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let fifty_ms = TimerQuantum::from_millis(50).unwrap();
        let quota = ProcessQuota::new(
            ten_ms,
            CpuQuota::unbounded(fifty_ms),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7000_0000).unwrap(), 4);
        let processes = SafeProcessSpace::new(16, 4, FkProcessSpace::<4, 8, 4>::new(span));
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let mut ipc = IpcReaction::new(processes, endpoints, CoreReaction::new());

        let ep = EndpointId::new(1);
        let epoch = ipc.open_endpoint(ep).unwrap();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_aligned(0x0090_0000).unwrap();

        ipc.spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
        ipc.spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();

        let ProcessCapOutcome::Granted(ch1) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };
        let ProcessCapOutcome::Granted(ch2) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom2,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };

        let ProcessMemoryOutcome::Allocated(env_page) = ipc
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert!(sim.mapping_at(dom1, vpage).is_some());

        // Enqueue dom1's Call + Move(env_page) and dom2's Receive into LinuxSimPlatform's per-domain trap queues:
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Call,
                ch1,
                [1, 2, 3, 4, 5, 6],
                CapTransfer::Move(env_page.slot()),
            )),
        );
        sim.enqueue_domain_trap(
            dom2,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Receive,
                ch2,
                [0; 6],
                CapTransfer::None,
            )),
        );

        // Step 1: dom1 calls -> blocks and activates dom2:
        let ev1 = sim.next_event();
        ipc.react(ev1, &mut sim);
        assert_eq!(sim.active_domain(), dom2);

        // Step 2: dom2 receives -> unmaps dom1's page automatically and delivers slot 1 to dom2!
        let ev2 = sim.next_event();
        ipc.react(ev2, &mut sim);
        assert!(
            sim.mapping_at(dom1, vpage).is_none(),
            "LinuxSimPlatform confirmed sender's moved page was unmapped"
        );
        ipc.apply_memory(
            dom2,
            ProcessMemoryOp::MapSlot {
                slot: CapSlot::new(1),
                vpage,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap();
        assert!(sim.mapping_at(dom2, vpage).is_some());
    }

    #[test]
    fn badger_abi_wire_frame_and_envelope_pool_match_badger_core_ipc_abi_bit_for_bit() {
        use badger_abi::{
            ChannelHandle, EnvelopePool, ExclusivePage, FkGate, FrozenEnvelope, IpcMessage,
            PageCourier, SafeGate, WireFrame,
        };
        use badger_core::{CapSlot, CapTransfer, IpcControl, IpcStatus, IpcVerb, SyscallPayload};

        fn decode_wire_to_core(frame: WireFrame) -> SyscallPayload {
            let x6 = frame.control_reg();
            let x7 = frame.slots_reg();
            let transfer_slot = CapSlot::new((x7 & 0xffff) as u16);
            let channel_slot = CapSlot::new(((x7 >> 16) & 0xffff) as u16);
            let transfer = match x6 & 0x3 {
                1 => CapTransfer::Move(transfer_slot),
                2 => CapTransfer::Freeze(transfer_slot),
                _ => CapTransfer::None,
            };
            let verb = IpcVerb::from_abi_byte(((x6 >> 8) & 0xff) as u8);
            let status = IpcStatus::from_abi_byte(((x6 >> 16) & 0xff) as u8);
            SyscallPayload::with_control(
                *frame.words(),
                IpcControl::new(verb, status, channel_slot, transfer),
            )
        }

        // Exhaustively verify all 10 IpcVerb and 6 IpcStatus wire encodings match badger-core:
        for (abi_verb, core_verb) in [
            (badger_abi::IpcVerb::Raw, IpcVerb::Raw),
            (badger_abi::IpcVerb::Send, IpcVerb::Send),
            (badger_abi::IpcVerb::Receive, IpcVerb::Receive),
            (badger_abi::IpcVerb::Call, IpcVerb::Call),
            (badger_abi::IpcVerb::TrySend, IpcVerb::TrySend),
            (badger_abi::IpcVerb::TryReceive, IpcVerb::TryReceive),
            (badger_abi::IpcVerb::Reply, IpcVerb::Reply),
            (badger_abi::IpcVerb::MapMmio, IpcVerb::MapMmio),
            (badger_abi::IpcVerb::IrqWait, IpcVerb::IrqWait),
            (badger_abi::IpcVerb::IrqAck, IpcVerb::IrqAck),
        ] {
            assert_eq!(abi_verb.to_abi_byte(), core_verb.to_abi_byte());
        }
        for (abi_status, core_status) in [
            (badger_abi::IpcStatus::Delivered, IpcStatus::Delivered),
            (badger_abi::IpcStatus::WouldBlock, IpcStatus::WouldBlock),
            (
                badger_abi::IpcStatus::InvalidCapability,
                IpcStatus::InvalidCapability,
            ),
            (
                badger_abi::IpcStatus::EndpointClosed,
                IpcStatus::EndpointClosed,
            ),
            (
                badger_abi::IpcStatus::TransferRejected,
                IpcStatus::TransferRejected,
            ),
            (badger_abi::IpcStatus::InvalidVerb, IpcStatus::InvalidVerb),
        ] {
            assert_eq!(abi_status.to_abi_byte(), core_status.to_abi_byte());
        }

        // Compose a batched 4 KiB envelope page from a reusable EnvelopePool:
        let mut pool = EnvelopePool::<2>::new();
        let mut lease = pool.acquire().unwrap();
        {
            let mut env = pool.envelope_mut(&mut lease).unwrap();
            env.begin_batch(0x4242);
            env.push_record(b"ping").unwrap();
            env.push_record(b"pong").unwrap();
        }
        let frozen_env = FrozenEnvelope::parse(pool.buffer(&lease).unwrap()).unwrap();
        assert_eq!(frozen_env.tag(), 0x4242);
        assert_eq!(frozen_env.record_count(), 2);

        // Send Call + Move through badger-abi PageCourier + SafeGate and verify exact badger-core decode:
        let mut fk = FkGate::<2>::empty();
        fk.enqueue(WireFrame::delivery(
            [0xdead, 0xbeef, 0, 0, 0, 0],
            badger_abi::CapTransfer::Freeze(badger_abi::CapSlot::new(5)),
        ));

        let mut courier = PageCourier::open(ChannelHandle::from_index(3), SafeGate::new(&mut fk));
        let reply = courier
            .call_moving(
                [0x4242, frozen_env.used_bytes() as u64, 0, 0, 0, 0],
                ExclusivePage::from_index(9),
            )
            .unwrap();
        assert_eq!(reply.words()[0], 0xdead);
        assert_eq!(
            reply.frozen_page().unwrap().slot(),
            badger_abi::CapSlot::new(5)
        );

        let outbound = fk.recorded(0).unwrap();
        let decoded = decode_wire_to_core(outbound);
        assert_eq!(decoded.control().verb(), IpcVerb::Call);
        assert_eq!(decoded.control().status(), IpcStatus::Delivered);
        assert_eq!(decoded.control().channel(), CapSlot::new(3));
        assert_eq!(decoded.transfer(), CapTransfer::Move(CapSlot::new(9)));
        assert_eq!(decoded.words()[0], 0x4242);
        assert_eq!(decoded.words()[1], frozen_env.used_bytes() as u64);

        // Verify IpcMessage words_only round-trip too:
        let msg = IpcMessage::words_only([1, 2, 3, 4, 5, 6]);
        assert_eq!(msg.words(), &[1, 2, 3, 4, 5, 6]);
        pool.release(lease).unwrap();
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn linux_sim_driver_reaction_maps_mmio_delivers_irq_and_unmaps_on_crash() {
        use badger_core::{
            CapSlot, CapTransfer, Capability, ContiguousFramePool, CoreReaction, CpuQuota,
            DomainId, DriverReaction, FrameAddress, FrameSpan, IpcVerb, IrqLine, KernelEvent,
            MmioCap, OwnedPageSpace, PageAccess, PageFaultRecord, ProcessBlueprint, ProcessCapOp,
            ProcessCapOutcome, ProcessQuota, ProcessSpec, ProcessTable, QuantumWindow, RamQuota,
            Reaction, RendezvousEndpointBank, RoundRobinSchedule, SafeEndpointBank, SafeIrqRouter,
            SafeProcessSpace, SafeSchedule, SandboxProfile, SyscallPayload, TableIrqRouter,
            TaskBootstrap, TimerQuantum, VirtualPage,
        };

        let mut sim = LinuxSimPlatform::new();

        let frames = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4200_0000).unwrap(),
            16,
        ));
        let window = QuantumWindow::new(
            TimerQuantum::from_micros(50).unwrap(),
            TimerQuantum::from_millis(50).unwrap(),
        )
        .unwrap();
        let sched = SafeSchedule::new(
            8,
            4,
            window,
            TimerQuantum::from_millis(2).unwrap(),
            RoundRobinSchedule::<4>::new(),
        );
        let procs = SafeProcessSpace::new(
            8,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(sched, OwnedPageSpace::<_, 16>::new(frames)),
        );
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let irqs = SafeIrqRouter::new(1020, 4, TableIrqRouter::<4>::new());
        let mut driver = DriverReaction::new(procs, endpoints, irqs, CoreReaction::new());

        let dom1 = DomainId::new(1);
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(1).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(2).unwrap(),
                TimerQuantum::from_millis(10).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::MMIO_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(dom1, 0x0040_0000, 0x0050_1000, 0).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();

        let pl011_frame = FrameAddress::from_aligned(0x0900_0000).unwrap();
        let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
        let ProcessCapOutcome::Granted(mmio_slot) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Mmio(MmioCap::new(FrameSpan::new(pl011_frame, 1)).unwrap()),
                },
                &mut sim,
            )
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(mmio_slot, CapSlot::new(0));
        assert_eq!(
            driver
                .bind_driver_irq(dom1, IrqLine::new(33), &mut sim)
                .unwrap(),
            CapSlot::new(1)
        );

        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::MapMmio,
                CapSlot::new(0),
                [0, 0x0070_0000, 0, 0, 0, 0],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqWait,
                CapSlot::new(1),
                [0; 6],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqAck,
                CapSlot::new(1),
                [0; 6],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::PageFault(PageFaultRecord::new(
                0xbad0_0000,
                badger_core::AccessAttempt::Write,
                badger_core::FaultKind::Unmapped,
            )),
        );

        // 1. MapMmio installs DeviceMmio mapping into LinuxSimPlatform
        let ev1 = sim.next_event();
        driver.react(ev1, &mut sim);
        assert_eq!(
            sim.mapping_at(dom1, mmio_vpage),
            Some((pl011_frame, PageAccess::DeviceMmio))
        );

        // 2. IrqWait parks driver -> 3. SPI 33 wakes driver -> 4. IrqAck rearms
        let ev2 = sim.next_event();
        driver.react(ev2, &mut sim);
        assert_eq!(driver.active_domain(), DomainId::KERNEL);

        driver.react(KernelEvent::Interrupt(IrqLine::new(33)), &mut sim);
        assert_eq!(driver.active_domain(), dom1);

        let ev4 = sim.next_event();
        driver.react(ev4, &mut sim);
        assert_eq!(driver.active_domain(), dom1);

        // 5. Driver crash unmaps MMIO page cleanly from LinuxSimPlatform
        let ev5 = sim.next_event();
        driver.react(ev5, &mut sim);
        assert!(sim.mapping_at(dom1, mmio_vpage).is_none());
        assert_eq!(driver.active_domain(), DomainId::KERNEL);
    }

    #[test]
    fn linux_sim_fdt_board_discovery_feeds_usable_ram_and_mmio_cap_bounds() {
        use badger_core::{
            BoardInventory, BoardLabel, BoundedDeviceTree, DeviceKind, DeviceTree, FkDeviceTree,
            IrqLine, MmioCap, PeripheralEntry, PeripheralList, PhysicalSpan,
            ReservedBlobDeviceTree, SpanList,
        };

        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap())
            .unwrap();
        let mut peripherals = PeripheralList::new();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::Pl011Uart,
                PhysicalSpan::new(0x0900_0000, 0x1000),
                None,
                Some(IrqLine::new(33)),
            ))
            .unwrap();
        let inventory = BoardInventory::new(
            BoardLabel::from_str_truncating("linux,dummy-virt"),
            4,
            ram,
            SpanList::new(),
            peripherals,
        );

        let dtb_span = PhysicalSpan::new(0x4000_0000, 0x2000).unwrap();
        let tree = ReservedBlobDeviceTree::new(
            dtb_span,
            BoundedDeviceTree::new(64 * 1024 * 1024, FkDeviceTree::yielding(inventory)),
        );
        let board = tree.discover().expect("decorated DeviceTree must succeed");
        assert!(!board.is_ram_usable(PhysicalSpan::new(0x4000_0000, 0x1000).unwrap()));
        assert!(board.is_ram_usable(PhysicalSpan::new(0x4020_0000, 0x10000).unwrap()));

        let uart = board.first_device(DeviceKind::Pl011Uart).unwrap();
        let uart_frames = uart.mmio().unwrap().to_frame_span().unwrap();
        assert_eq!(uart_frames.count(), 1);
        assert!(MmioCap::new(uart_frames).is_some());
        assert_eq!(uart.irq(), Some(IrqLine::new(33)));
    }

    #[test]
    fn linux_sim_dma_driver_typestate_ring_respects_dma_cap_and_non_coherent_cache() {
        use core::num::NonZeroU16;

        use badger_abi::{CapSlot as AbiCapSlot, DmaHandle, ExclusivePage};
        use badger_core::{
            ArrayCapTable, CapRequirement, CapTable, Capability, DmaCap, DmaStreamId, SafeCapTable,
            SandboxProfile,
        };
        use badger_dma::{
            CacheAction, CacheEvent, CoherentDma, DeviceResetProof, DmaAddress, DmaBuf,
            DmaDirection, DmaPage, DmaRange, DmaRing, FkCache, FkDma, RingOccupancy, SafeDma,
        };

        // Kernel grants an attenuated DmaCap (stream 0, max 2 pages) to a DMA driver sandbox:
        let mut caps = SafeCapTable::new(
            SandboxProfile::DMA_DRIVER,
            8,
            16,
            ArrayCapTable::<16>::new(),
        );
        let dma_cap = DmaCap::new(DmaStreamId::new(0), NonZeroU16::new(2).unwrap());
        let core_dma_slot = caps.grant(Capability::Dma(dma_cap)).unwrap();
        assert!(caps
            .resolve(core_dma_slot)
            .unwrap()
            .satisfies(CapRequirement::SubmitDma {
                stream: DmaStreamId::new(0),
                pages: NonZeroU16::new(1).unwrap(),
            })
            .is_ok());

        // User-space #![forbid(unsafe_code)] driver constructs a 4 KiB page-aligned typestate ring:
        let dma_handle = DmaHandle::new(AbiCapSlot::new(core_dma_slot.index()));
        let mut ring = DmaRing::<DmaPage, 2>::new(dma_handle);
        let mut channel = CoherentDma::<_, _, 4>::new(
            SafeDma::new(FkDma::<4>::with_latency(1)),
            FkCache::<8>::new(),
        );

        let slot0 = ring
            .insert_ready(DmaBuf::new(
                DmaPage::zeroed(),
                ExclusivePage::from_index(1),
                DmaAddress::new(0x4020_0000),
            ))
            .unwrap();
        let slot1 = ring
            .insert_ready(DmaBuf::new(
                DmaPage::zeroed(),
                ExclusivePage::from_index(2),
                DmaAddress::new(0x4020_1000),
            ))
            .unwrap();

        let mut tx = ring.take_slot(slot0).unwrap();
        let tx_range = tx.write_from(0, b"badger-virtio-blk-sector").unwrap();
        ring.put_ready(slot0, tx).unwrap();

        let _t0 = ring
            .submit_slot(slot0, &mut channel, tx_range, DmaDirection::ToDevice)
            .unwrap();
        let _t1 = ring
            .submit_slot(
                slot1,
                &mut channel,
                DmaRange::full(512),
                DmaDirection::FromDevice,
            )
            .unwrap();
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 0, 2, 0));

        // First poll ticks both Pending; next two complete slot0 and slot1:
        assert_eq!(ring.poll_any(&mut channel).unwrap(), None);
        let c0 = ring.poll_any(&mut channel).unwrap().unwrap();
        let c1 = ring.poll_any(&mut channel).unwrap().unwrap();
        assert_eq!(c0.bytes_transferred(), 24);
        assert_eq!(c1.bytes_transferred(), 512);

        // Non-coherent cache maintenance cleaned slot0 before submit, clean+invalidated slot1
        // before FromDevice submit, and invalidated slot1 on completion:
        assert_eq!(channel.cache().len(), 3);
        assert_eq!(
            channel.cache().get(0),
            Some(CacheEvent::new(
                CacheAction::Clean,
                DmaAddress::new(0x4020_0000),
                24
            ))
        );
        assert_eq!(
            channel.cache().get(1),
            Some(CacheEvent::new(
                CacheAction::CleanAndInvalidate,
                DmaAddress::new(0x4020_1000),
                512
            ))
        );
        assert_eq!(
            channel.cache().get(2),
            Some(CacheEvent::new(
                CacheAction::Invalidate,
                DmaAddress::new(0x4020_1000),
                512
            ))
        );

        // Simulate device fault -> abort in-flight transfer into quarantine and recover via reset proof:
        let _t2 = ring
            .submit_slot(
                slot0,
                &mut channel,
                DmaRange::full(64),
                DmaDirection::Bidirectional,
            )
            .unwrap();
        assert_eq!(ring.abort_all(&mut channel).unwrap(), 1);
        assert_eq!(ring.occupancy().quarantined(), 1);
        let proof = DeviceResetProof::new(dma_handle, 1);
        assert_eq!(ring.reclaim_quarantined(&proof), 1);
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 2, 0, 0));
    }

    #[test]
    fn linux_sim_driver_crash_quarantines_dma_frames_and_emits_quiesce_intent() {
        use core::num::{NonZeroU16, NonZeroU64};

        use badger_core::{
            CapFault, Capability, ContiguousFramePool, DmaCap, DmaGuardedPageSpace, DriverReaction,
            FrameFault, MemoryFault, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome, ProcessDma,
            ProcessMemoryOutcome, QuarantineFault, Reaction, RendezvousEndpointBank,
            SafeDmaQuarantine, SafeEndpointBank, SafeIrqRouter, StreamResetProof,
            TableDmaQuarantine, TableIrqRouter,
        };

        let mut sim = LinuxSimPlatform::new();
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(5).unwrap(),
                TimerQuantum::from_millis(20).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        // Tight 3-frame RAM pool: 1 normal driver frame, 1 DMA-active frame, 1 spare frame.
        let span = FrameSpan::new(FrameAddress::from_aligned(0x7400_0000).unwrap(), 3);
        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 4>::new(ContiguousFramePool::<1>::new(span)),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );
        let processes = SafeProcessSpace::new(
            16,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let irqs = SafeIrqRouter::new(64, 8, TableIrqRouter::<8>::new());
        let mut driver = DriverReaction::new(processes, endpoints, irqs, CoreReaction::new());

        let drv = DomainId::new(1);
        let app = DomainId::new(2);
        let drv_v2 = DomainId::new(3);
        let stream = DmaStreamId::new(0);
        let dma_irq = IrqLine::new(40);

        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(app, 0x50_0000, 0x50_2000, 2).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();

        let _irq_slot = driver.bind_driver_irq(drv, dma_irq, &mut sim).unwrap();
        let ProcessCapOutcome::Granted(dma_slot) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };

        let v_norm = VirtualPage::from_aligned(0x0080_0000).unwrap();
        let v_dma = VirtualPage::from_aligned(0x0080_1000).unwrap();
        let ProcessMemoryOutcome::Allocated(norm_alloc) = driver
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v_norm,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated normal page");
        };
        let ProcessMemoryOutcome::Allocated(dma_alloc) = driver
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v_dma,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated DMA page");
        };

        // Pin dma_alloc for active hardware DMA:
        assert_eq!(
            driver.pin_dma_page(drv, dma_slot, dma_alloc.slot()),
            Ok(dma_alloc.frame())
        );

        // Simulate `panic = "abort"` crash (synchronous page fault) in DMA driver while DMA is in flight:
        driver.react(
            KernelEvent::PageFault(PageFaultRecord::new(
                0xdead_beef,
                AccessAttempt::Write,
                FaultKind::PrivilegeViolation,
            )),
            &mut sim,
        );

        // 1. Driver was contained, switched to innocent app, and Platform was ordered to QuiesceDma(stream):
        assert_eq!(driver.active_domain(), app);
        assert_eq!(sim.active_domain(), app);
        assert!(sim.mapping_at(drv, v_norm).is_none());
        assert!(sim.mapping_at(drv, v_dma).is_none());
        assert_eq!(sim.quiesced_dma_streams(), &[stream]);

        // 2. Bystander app can allocate the normal recycled frame + spare frame, NEVER the quarantined DMA frame:
        let app_v0 = VirtualPage::from_aligned(0x0090_0000).unwrap();
        let app_v1 = VirtualPage::from_aligned(0x0090_1000).unwrap();
        let app_v2 = VirtualPage::from_aligned(0x0090_2000).unwrap();
        let ProcessMemoryOutcome::Allocated(a0) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v0,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessMemoryOutcome::Allocated(a1) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v1,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert_ne!(a0.frame(), dma_alloc.frame());
        assert_ne!(a1.frame(), dma_alloc.frame());
        assert_eq!(a0.frame(), norm_alloc.frame());
        assert_eq!(
            driver.apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v2,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            ),
            Err(ProcessFault::Capability(CapFault::Memory(
                MemoryFault::Pool(FrameFault::Exhausted)
            )))
        );

        // 3. Recovery path A: restarted driver v2 rebinds the quarantined DMA frame directly:
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv_v2, 0x60_0000, 0x60_2000, 3).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(dma_slot_v2) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv_v2,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };
        let rebound = driver.rebind_dma_stream(drv_v2, dma_slot_v2).unwrap();
        assert_eq!(rebound.frames(), &[dma_alloc.frame()]);

        // 4. Recovery path B: drv_v2 terminates -> frame re-quarantines -> reset proof recycles it to pool!
        driver
            .terminate_process(drv_v2, ExitReason::Killed, &mut sim)
            .unwrap();
        assert_eq!(sim.quiesced_dma_streams(), &[stream, stream]);
        let proof = StreamResetProof::new(stream, NonZeroU64::new(1).unwrap());
        let reclaimed = driver.reclaim_dma_stream(proof).unwrap();
        assert_eq!(reclaimed.frames(), &[dma_alloc.frame()]);
        assert_eq!(
            driver.reclaim_dma_stream(proof),
            Err(ProcessFault::Quarantine(QuarantineFault::StaleResetProof))
        );

        // Now app can finally allocate the reset-verified physical frame:
        let ProcessMemoryOutcome::Allocated(a2) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v2,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert_eq!(a2.frame(), dma_alloc.frame());
    }
}
