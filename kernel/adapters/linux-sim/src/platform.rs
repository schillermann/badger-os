use std::collections::{BTreeMap, VecDeque};
use std::thread;

use badger_core::{
    AsidSupport, Console, DomainId, EventSource, FkIrqChip, FkTimer, FrameAddress,
    HardwareCapabilities, IommuSupport, IrqLine, KernelEvent, KernelIntent, Mmu, PacSupport,
    PageAccess, PageMapping, Platform, PlatformFault, SafeTimer, Scribe, Timer,
    TimerIrqEventSource, TimerQuantum, VirtualPage,
};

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

/// Hosted Linux user-space [`Platform`] emulating protection domains, TLB shootdowns, and timer ticks.
pub struct LinuxSimPlatform {
    capabilities: HardwareCapabilities,
    mmu: SimulatedMmu,
    interrupts: SimulatedInterrupts,
    events: VecDeque<KernelEvent>,
}

impl LinuxSimPlatform {
    /// Primary code-free constructor binding configurable [`HardwareCapabilities`].
    pub const fn with_capabilities(capabilities: HardwareCapabilities) -> Self {
        Self {
            capabilities,
            mmu: SimulatedMmu::new(),
            interrupts: SimulatedInterrupts::new(),
            events: VecDeque::new(),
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
        self.events.push_back(event);
    }

    /// Returns the currently active simulated [`DomainId`].
    pub const fn active_domain(&self) -> DomainId {
        self.mmu.active_domain
    }

    /// Returns the simulated `(FrameAddress, PageAccess)` mapped at `(domain, page)`.
    #[must_use]
    pub fn mapping_at(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.mmu.mappings.get(&(domain, page)).copied()
    }

    /// Returns the number of simulated `FlushTlb` intents executed.
    pub const fn tlb_flushes(&self) -> usize {
        self.mmu.tlb_flushes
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
        self.events
            .pop_front()
            .or_else(|| self.interrupts.poll_event())
            .unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        intent.execute(
            &mut self.mmu,
            &mut self.interrupts.irq_chip,
            &mut self.interrupts.timer,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::{
        AsidCompensatedPlatform, BoundedPageSpace, CheckedMmuPlatform, FrameDisposition, FrameSpan,
        OwnershipGuardedPlatform, OwnershipTransition, PageSpace,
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
        use badger_core::{FkConsole, Kernel, LiveKernel, Microkernel, PeriodicTimerPlatform};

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
}
