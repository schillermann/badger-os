use std::collections::{BTreeMap, VecDeque};
use std::thread;

use badger_core::{
    Adapter, AdapterFault, AsidSupport, Console, DomainId, FrameAddress, HardwareCapabilities,
    IommuSupport, KernelEvent, KernelIntent, PacSupport, PageAccess, Scribe, VirtualPage,
};

/// Software protection-domain translation table used by [`LinuxSimAdapter`].
#[derive(Default)]
struct SimulatedMmu {
    active_domain: Option<DomainId>,
    mappings: BTreeMap<(DomainId, VirtualPage), (FrameAddress, PageAccess)>,
    tlb_flushes: usize,
}

impl SimulatedMmu {
    fn new() -> Self {
        Self::default()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        match intent {
            KernelIntent::ActivateDomain(domain) => {
                self.active_domain = Some(domain);
                Ok(())
            }
            KernelIntent::MapPage {
                domain,
                page,
                frame,
                access,
            } => {
                self.mappings.insert((domain, page), (frame, access));
                Ok(())
            }
            KernelIntent::UnmapPage { domain, page } => self
                .mappings
                .remove(&(domain, page))
                .map(|_| ())
                .ok_or(AdapterFault::NotMapped),
            KernelIntent::FlushTlb => {
                self.tlb_flushes = self.tlb_flushes.saturating_add(1);
                Ok(())
            }
            KernelIntent::AcknowledgeIrq(_) => Ok(()),
        }
    }
}

/// Hosted Linux user-space [`Adapter`] emulating protection domains, TLB shootdowns, and events.
pub struct LinuxSimAdapter {
    capabilities: HardwareCapabilities,
    mmu: SimulatedMmu,
    events: VecDeque<KernelEvent>,
}

impl LinuxSimAdapter {
    /// Constructs a simulated host adapter with configurable [`HardwareCapabilities`].
    pub fn with_capabilities(capabilities: HardwareCapabilities) -> Self {
        Self {
            capabilities,
            mmu: SimulatedMmu::new(),
            events: VecDeque::new(),
        }
    }

    /// Constructs the default Linux host simulator profile (software-flushed TLB, safe-Rust DMA policy).
    pub fn new() -> Self {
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

    /// Looks up the simulated `(FrameAddress, PageAccess)` currently mapped at `(domain, page)`.
    pub fn lookup(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.mmu.mappings.get(&(domain, page)).copied()
    }

    /// Returns the number of simulated `FlushTlb` intents executed.
    pub fn tlb_flushes(&self) -> usize {
        self.mmu.tlb_flushes
    }
}

impl Default for LinuxSimAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl Adapter for LinuxSimAdapter {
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
        self.events.pop_front().unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        self.mmu.apply(intent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::AsidCompensatedAdapter;

    #[test]
    fn linux_sim_adapter_tracks_mappings_and_compensates_missing_asid() {
        let mut sim = LinuxSimAdapter::new();
        let dom1 = DomainId::new(1);
        let vpage = VirtualPage::from_page_number(16);
        let frame = FrameAddress::from_frame_index(64);

        {
            let mut decorated = AsidCompensatedAdapter::new(&mut sim);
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

        assert_eq!(sim.tlb_flushes(), 1);
        assert_eq!(
            sim.lookup(dom1, vpage),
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
            Err(AdapterFault::NotMapped)
        );
    }
}
